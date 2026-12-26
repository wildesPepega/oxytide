//! The decoder of one deck: on a thread of its own, it reads the stream, decodes it, turns it into
//! stereo at the rate the engine picked for it and feeds it into the deck's ring buffer, about a
//! second ahead of what is heard. When the ring is full it waits; the output callback never waits
//! for it.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use rubato::Resampler as _;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, Track};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use super::stream::{Plan, StreamReader, Stopper, Supply};
use crate::envelope::{Meter, PER_SECOND};
use crate::manifest::Source;

/// A saved song that cannot be read (changed on disk, or another installation's).
#[derive(Debug)]
pub struct Damaged(pub String);

impl std::fmt::Display for Damaged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Damaged {}

/// A saved DASH song read from a later segment on: the initialisation segment, then the audio
/// from `jump` on (as a stream would send it).
struct Spliced {
    inner: crate::download::crypto::Reader,
    init_len: u64,
    jump: u64,
    pos: u64,
}

impl std::io::Read for Spliced {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        use std::io::Seek as _;
        if self.pos < self.init_len {
            let n = (self.init_len - self.pos).min(out.len() as u64) as usize;
            self.inner.seek(std::io::SeekFrom::Start(self.pos))?;
            let n = self.inner.read(&mut out[..n])?;
            self.pos += n as u64;
            if self.pos == self.init_len {
                self.inner.seek(std::io::SeekFrom::Start(self.jump))?;
            }
            return Ok(n);
        }
        let n = self.inner.read(out)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl std::io::Seek for Spliced {
    fn seek(&mut self, _: std::io::SeekFrom) -> std::io::Result<u64> {
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "not seekable"))
    }
}

impl MediaSource for Spliced {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

/// Frames the resampler takes at once.
const CHUNK: usize = 1024;

/// What the decoder found out once the stream was open.
#[derive(Clone, Copy, Debug)]
pub struct Ready {
    /// Length of the track in seconds (0 if unknown).
    pub duration: f64,
    /// Where in the track the first frame of the ring is.
    pub start: f64,
    /// The stream's own sample rate, channels and bits per sample (lossless only).
    pub rate: u32,
    pub channels: u16,
    pub bits: Option<u32>,
}

/// Shared between a deck's decoder thread and the engine.
#[derive(Default)]
pub struct Status {
    ready: OnceLock<Ready>,
    /// Every frame of the track is in the ring.
    finished: AtomicBool,
    /// Frames in the ring after the decoder's last write.
    filled: AtomicU64,
    /// Frames put into the ring so far.
    written: AtomicU64,
    /// The loudness the engine has not taken yet, and the second it begins at. One decoder's pieces follow
    /// each other, so there is never more than one here.
    measured: Mutex<Option<(f64, Vec<u8>)>>,
    /// For a stream, once it is open.
    supply: OnceLock<Supply>,
    failed: Mutex<Option<Failure>>,
}

#[derive(Clone, Debug)]
pub struct Failure {
    pub message: String,
    /// For lack of a connection.
    pub is_lost: bool,
}

impl Status {
    pub fn ready(&self) -> Option<Ready> {
        self.ready.get().copied()
    }

    pub fn finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }

    /// Frames waiting in the ring as of the decoder's last write (it stops writing while the
    /// ring is full, so a paused deck that is ready shows a full ring).
    pub fn filled(&self) -> u64 {
        self.filled.load(Ordering::Relaxed)
    }

    /// Frames put into the ring so far; once the decoder has failed there will be no more.
    pub fn written(&self) -> u64 {
        self.written.load(Ordering::Relaxed)
    }

    fn hand_over(&self, meter: &mut Meter) {
        let Ok(mut measured) = self.measured.lock() else { return };
        let Some((from, values)) = meter.take() else { return };
        match &mut *measured {
            Some((_, waiting)) => waiting.extend(values),
            None => *measured = Some((from, values)),
        }
    }

    pub fn take_measured(&self) -> Option<(f64, Vec<u8>)> {
        self.measured.lock().ok()?.take()
    }

    /// See `Supply::ahead`; `None` while the stream is not open.
    pub fn ahead(&self) -> Option<(u64, bool)> {
        // the end of the audio can come before that of the file, which is not fetched any further then
        if self.finished() {
            return Some((0, true));
        }
        self.supply.get().map(Supply::ahead)
    }

    pub fn failed(&self) -> Option<Failure> {
        self.failed.lock().ok()?.clone()
    }
}

/// Stops a decoder from another thread; it notices within a few milliseconds.
#[derive(Clone, Default)]
pub struct Halt(Arc<Halted>);

#[derive(Default)]
struct Halted {
    stop: AtomicBool,
    /// The stream's download, to wake a decoder waiting for bytes.
    stopper: Mutex<Option<Stopper>>,
}

impl Halt {
    pub fn stop(&self) {
        self.0.stop.store(true, Ordering::Relaxed);
        if let Some(s) = self.0.stopper.lock().ok().and_then(|s| s.clone()) {
            s.stop();
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.0.stop.load(Ordering::Relaxed)
    }

    /// See `Stopper::is_lost`.
    pub fn is_lost(&self) -> bool {
        self.0.stopper.lock().is_ok_and(|stopper| stopper.as_ref().is_some_and(Stopper::is_lost))
    }

    /// Stops `reader` too, now if it was stopped before.
    fn hold(&self, reader: StreamReader) -> StreamReader {
        if let Ok(mut s) = self.0.stopper.lock() {
            *s = Some(reader.stopper());
        }
        if self.is_stopped() {
            reader.stopper().stop();
        }
        reader
    }

    /// How many threads and others hold on to this.
    #[cfg(test)]
    pub fn holders(&self) -> usize {
        Arc::strong_count(&self.0)
    }
}

/// The decoder thread of a deck. Dropping it stops the thread (without waiting for it).
pub struct Feed {
    pub status: Arc<Status>,
    halt: Halt,
    thread: Option<JoinHandle<()>>,
}

impl Feed {
    /// Decode `source` from `start_at` seconds into `ring` at `out_rate`. `known_duration` is the
    /// track length TIDAL gives, for streams that do not say. An `out_rate` of 0 is decided by the
    /// engine once the stream's own rate is known (see `Status::ready`): the decoder waits for it.
    pub fn start(source: Source, codec: Option<String>, start_at: f64, known_duration: f64, out_rate: Arc<AtomicU32>, ring: rtrb::Producer<f32>) -> Self {
        let status = Arc::new(Status::default());
        let halt = Halt::default();
        let (st, halted) = (status.clone(), halt.clone());
        let thread = std::thread::Builder::new()
            .name("oxytide-decode".into())
            .spawn(move || {
                let mut job = Job { halt: halted, ring, out_rate };
                if let Err(e) = job.run(&source, codec.as_deref(), start_at, known_duration, &st) {
                    if !job.stopped() {
                        let message = crate::http::describe(&e);
                        log::warn!("decoding failed: {message}");
                        if let Ok(mut f) = st.failed.lock() {
                            *f = Some(Failure { message, is_lost: job.halt.is_lost() });
                        }
                        crate::wake::wake();
                    }
                }
            })
            .map_err(|e| log::error!("no decoder thread: {e}"))
            .ok();
        if thread.is_none() {
            if let Ok(mut f) = status.failed.lock() {
                *f = Some(Failure { message: "no decoder thread".into(), is_lost: false });
            }
        }
        Self { status, halt, thread }
    }

    pub fn stop(&self) {
        self.halt.stop();
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.stop();
        // the thread ends on its own; nobody needs to wait for it
        drop(self.thread.take());
    }
}

/// `rate` is the packet's own: for HE-AAC the container names twice the rate the core is decoded at.
pub fn measure(meter: &mut Option<Meter>, rate: u32, start: f64, stereo: &[f32]) {
    let meter = meter.get_or_insert_with(|| Meter::new(rate, start));
    meter.set_rate(rate);
    meter.push(stereo);
}

/// The bytes of `source` from `start_at` seconds on, or from the last segment before that, with what they
/// probably are and the second they begin at. `fetch` opens what comes over the network.
fn locate(source: &Source, codec: Option<&str>, start_at: f64, fetch: impl FnOnce(Plan) -> Result<Box<dyn MediaSource>>) -> Result<(Box<dyn MediaSource>, Hint, f64)> {
    let mut hint = Hint::new();
    let file_hint = match codec {
        Some(c) if c.starts_with("FLAC") => "flac",
        Some(c) if c.starts_with("MP4A") || c.starts_with("AAC") => "m4a",
        _ => "flac",
    };
    let (reader, offset): (Box<dyn MediaSource>, f64) = match source {
        Source::File(url) => {
            hint.with_extension(file_hint);
            (fetch(Plan::File(url.clone()))?, 0.0)
        }
        Source::Segments { init, media, starts } => {
            hint.with_extension("mp4");
            // start at the segment that holds start_at
            let k = starts.iter().rposition(|s| *s <= start_at).unwrap_or(0);
            let urls = std::iter::once(init.clone()).chain(media[k..].iter().cloned()).collect();
            (fetch(Plan::Sequence(urls))?, starts.get(k).copied().unwrap_or(0.0))
        }
        Source::Local(local) => {
            let reader = crate::download::crypto::Reader::open(&local.path, &local.key, local.track_id).map_err(|e| anyhow!(Damaged(e.to_string())))?;
            match &local.segments {
                None => {
                    hint.with_extension(file_hint);
                    (Box::new(reader), 0.0)
                }
                Some(seg) => {
                    hint.with_extension("mp4");
                    let k = seg.starts.iter().rposition(|s| *s <= start_at).unwrap_or(0);
                    let jump = seg.offsets.get(k).copied().unwrap_or(seg.init_len);
                    (Box::new(Spliced { inner: reader, init_len: seg.init_len, jump, pos: 0 }), seg.starts.get(k).copied().unwrap_or(0.0))
                }
            }
        }
    };
    Ok((reader, hint, offset))
}

/// The audio track of a stream, packet by packet.
struct Song {
    format: Box<dyn FormatReader>,
    track: Track,
    decoder: Box<dyn Decoder>,
    /// As the container names it, see `measure`.
    rate: u32,
    is_seekable: bool,
    samples: Option<SampleBuffer<f32>>,
    /// The last packet, interleaved.
    stereo: Vec<f32>,
}

enum Next {
    /// `stereo` holds a packet with this rate of its own.
    Audio(u32),
    /// A damaged packet, or one of another track.
    Nothing,
    End,
}

impl Song {
    fn open(reader: Box<dyn MediaSource>, hint: &Hint) -> Result<Self> {
        let is_seekable = reader.is_seekable();
        let mss = MediaSourceStream::new(reader, MediaSourceStreamOptions::default());
        let probed = symphonia::default::get_probe()
            .format(hint, mss, &FormatOptions { enable_gapless: true, ..Default::default() }, &MetadataOptions::default())
            .context("unknown stream format")?;
        let format = probed.format;
        let track = format
            .default_track()
            .filter(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .or_else(|| format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL))
            .ok_or_else(|| anyhow!("no audio in the stream"))?
            .clone();
        let rate = track.codec_params.sample_rate.ok_or_else(|| anyhow!("stream without a sample rate"))?;
        let decoder =
            symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).map_err(|e| anyhow!("unsupported codec: {e}"))?;
        Ok(Self { format, track, decoder, rate, is_seekable, samples: None, stereo: Vec::new() })
    }

    fn next(&mut self) -> Result<Next> {
        let packet = match self.format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(Next::End),
            Err(SymError::ResetRequired) => return Ok(Next::End),
            Err(e) => return Err(anyhow!("reading the stream: {e}")),
        };
        if packet.track_id() != self.track.id {
            return Ok(Next::Nothing);
        }
        let decoded = match self.decoder.decode(&packet) {
            Ok(d) => d,
            // a damaged packet: skip it, as players do
            Err(SymError::DecodeError(e)) => {
                log::debug!("skipped a damaged packet: {e}");
                return Ok(Next::Nothing);
            }
            Err(e) => return Err(anyhow!("decoding: {e}")),
        };
        let spec = *decoded.spec();
        let frames = decoded.frames();
        if frames == 0 {
            return Ok(Next::Nothing);
        }
        let buf = match &mut self.samples {
            Some(b) if b.capacity() >= frames * spec.channels.count() => b,
            _ => self.samples.insert(SampleBuffer::new(decoded.capacity() as u64, spec)),
        };
        buf.copy_interleaved_ref(decoded);
        let channels = spec.channels.count().max(1);
        self.stereo.clear();
        for frame in buf.samples().chunks_exact(channels) {
            let (l, r) = if channels == 1 { (frame[0], frame[0]) } else { (frame[0], frame[1]) };
            self.stereo.push(l);
            self.stereo.push(r);
        }
        Ok(Next::Audio(spec.rate))
    }
}

/// `read_all` takes no more than this from the network, and so no packet can be larger. 20 minutes at
/// 320 kbit/s are 48 MB.
const MOST_BYTES: u64 = 64 * 1024 * 1024;
/// `read_all` takes no longer than this, whatever the server does.
const PATIENCE: Duration = Duration::from_secs(600);

/// What `read_all` hands on.
pub struct Piece<'a> {
    /// The packet's own rate, see `measure`.
    pub rate: u32,
    /// Interleaved; empty for a packet that gave no audio.
    pub stereo: &'a [f32],
    /// How long it took, without the time spent waiting for the server.
    pub worked: Duration,
}

/// Calls `each` with every packet of `source` from its start, until it says `false`.
pub fn read_all(source: &Source, codec: Option<&str>, halt: &Halt, each: &mut dyn FnMut(Piece) -> bool) -> Result<()> {
    read_within(source, codec, halt, MOST_BYTES, PATIENCE, each)
}

fn read_within(source: &Source, codec: Option<&str>, halt: &Halt, bytes: u64, time: Duration, each: &mut dyn FnMut(Piece) -> bool) -> Result<()> {
    let mut began = Instant::now();
    let until = began + time;
    let left = Arc::new(AtomicU64::new(bytes));
    let waited = Arc::new(AtomicU64::new(0));
    let open = |may_seek| {
        let (reader, hint, _) = locate(source, codec, 0.0, |plan| {
            let inner = halt.hold(StreamReader::start_aside(plan));
            let asked = Instant::now();
            inner.ready().context("opening the stream")?;
            waited.fetch_add(nanoseconds(asked), Ordering::Relaxed);
            Ok(Box::new(Bounded { inner, may_seek, left: left.clone(), until, waited: waited.clone() }))
        })?;
        Song::open(reader, &hint)
    };
    // symphonia goes through a whole MP4 file that can seek before it begins, and so would fetch it twice
    let mut song = match open(false) {
        Err(e) if matches!(source, Source::File(_)) && lacks_index(&e) => open(true)?,
        opened => opened?,
    };
    loop {
        if halt.is_stopped() {
            return Err(anyhow!("stopped"));
        }
        if Instant::now() >= until {
            return Err(anyhow!("the stream takes too long"));
        }
        let rate = match song.next()? {
            Next::Audio(rate) => rate,
            Next::Nothing => {
                song.stereo.clear();
                song.rate
            }
            Next::End => return Ok(()),
        };
        let worked = began.elapsed().saturating_sub(Duration::from_nanos(waited.swap(0, Ordering::Relaxed)));
        if !each(Piece { rate, stereo: &song.stereo, worked }) {
            return Ok(());
        }
        began = Instant::now();
    }
}

/// An MP4 file whose packets came before what says where they are.
fn lacks_index(error: &anyhow::Error) -> bool {
    matches!(error.downcast_ref(), Some(SymError::Unsupported("isomp4: missing moov atom")))
}

fn nanoseconds(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

/// A stream for `read_all`.
struct Bounded {
    inner: StreamReader,
    may_seek: bool,
    /// Bytes that `read_all` may still take.
    left: Arc<AtomicU64>,
    until: Instant,
    /// Nanoseconds spent in the reader since `read_all` looked last.
    waited: Arc<AtomicU64>,
}

impl std::io::Read for Bounded {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let began = Instant::now();
        let left = self.left.load(Ordering::Relaxed);
        if left == 0 || began >= self.until {
            return Err(std::io::Error::other("the stream is too long"));
        }
        let most = usize::try_from(left).unwrap_or(usize::MAX).min(out.len());
        let n = self.inner.read(&mut out[..most])?;
        self.left.fetch_sub(n as u64, Ordering::Relaxed);
        self.waited.fetch_add(nanoseconds(began), Ordering::Relaxed);
        Ok(n)
    }
}

impl std::io::Seek for Bounded {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(to)
    }
}

impl MediaSource for Bounded {
    fn is_seekable(&self) -> bool {
        self.may_seek && self.inner.is_seekable()
    }

    fn byte_len(&self) -> Option<u64> {
        self.inner.byte_len()
    }
}

struct Job {
    halt: Halt,
    ring: rtrb::Producer<f32>,
    out_rate: Arc<AtomicU32>,
}

/// The decoder's view of a deck's position: decoded frames are dropped until `skip` is 0.
struct Output {
    resampler: Option<rubato::Fft<f32>>,
    /// Interleaved stereo waiting for the resampler.
    pending: Vec<f32>,
    out_buf: Vec<f32>,
    /// Resampler output still to drop (its delay).
    delay: usize,
    in_frames: u64,
    out_frames: u64,
    ratio: f64,
}

impl Job {
    fn stopped(&self) -> bool {
        self.halt.is_stopped() || self.ring.is_abandoned()
    }

    fn open(&self, plan: Plan, status: &Status) -> Result<StreamReader> {
        let reader = self.halt.hold(StreamReader::start(plan));
        if self.stopped() {
            reader.stopper().stop();
        }
        reader.ready().context("opening the stream")?;
        let _ = status.supply.set(reader.supply());
        Ok(reader)
    }

    fn run(&mut self, source: &Source, codec: Option<&str>, start_at: f64, known_duration: f64, status: &Status) -> Result<()> {
        let began = std::time::Instant::now();
        let (reader, hint, offset) = locate(source, codec, start_at, |plan| Ok(Box::new(self.open(plan, status)?)))?;
        log::debug!("stream open after {:?}", began.elapsed());
        let mut song = Song::open(reader, &hint)?;
        let rate = song.rate;
        let duration = match song.track.codec_params.n_frames {
            Some(n) if n > 0 && song.is_seekable => n as f64 / f64::from(rate),
            _ => known_duration,
        };

        // frames of the track (at its own rate) to drop before the first one heard
        let mut skip: u64 = 0;
        let mut start = offset;
        if start_at - offset > 0.05 {
            if song.is_seekable {
                let seeked = song
                    .format
                    .seek(SeekMode::Accurate, SeekTo::Time { time: Time::from(start_at), track_id: Some(song.track.id) })
                    .map_err(|e| anyhow!("seeking failed: {e}"))?;
                song.decoder.reset();
                // a timestamp in the track's time base: with codecs we play that is the sample rate
                start = seeked.required_ts as f64 / f64::from(rate);
                skip = seeked.required_ts.saturating_sub(seeked.actual_ts);
            } else {
                skip = ((start_at - offset) * f64::from(rate)) as u64;
                start = start_at;
            }
        }
        log::debug!("decoder ready after {:?} (at {start:.2} s)", began.elapsed());
        let params = &song.track.codec_params;
        let channels = params.channels.map_or(2, |c| u16::try_from(c.count()).unwrap_or(2));
        let bits = params.bits_per_sample.filter(|b| (1..=64).contains(b));
        let _ = status.ready.set(Ready { duration, start: start.max(0.0), rate, channels, bits });
        crate::wake::wake();

        // the engine picks the rate to write at, now that it knows the stream's
        let out_rate = loop {
            let r = self.out_rate.load(Ordering::Acquire);
            if r > 0 {
                break r;
            }
            if self.stopped() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        let mut out = Output::new(rate, out_rate)?;
        let mut meter = None;
        loop {
            if self.stopped() {
                return Ok(());
            }
            let packet_rate = match song.next()? {
                Next::Audio(rate) => rate,
                Next::Nothing => continue,
                Next::End => break,
            };
            let stereo = &song.stereo;
            let mut from = 0;
            if skip > 0 {
                let n = (skip as usize).min(stereo.len() / 2);
                skip -= n as u64;
                from = n * 2;
            }
            out.push(&stereo[from..], &mut self.ring, &self.halt.0.stop)?;
            let waiting = self.ring.buffer().capacity() - self.ring.slots();
            status.filled.store((waiting / 2) as u64, Ordering::Relaxed);
            status.written.store(out.out_frames, Ordering::Relaxed);
            measure(&mut meter, packet_rate, start.max(0.0), &stereo[from..]);
            if let Some(meter) = meter.as_mut().filter(|m| m.finished() >= PER_SECOND) {
                status.hand_over(meter);
            }
        }
        if let Some(meter) = &mut meter {
            status.hand_over(meter);
        }
        out.finish(&mut self.ring, &self.halt.0.stop)?;
        status.finished.store(true, Ordering::Release);
        crate::wake::wake();
        Ok(())
    }
}

impl Output {
    fn new(in_rate: u32, out_rate: u32) -> Result<Self> {
        let resampler = if in_rate == out_rate {
            None
        } else {
            Some(rubato::Fft::<f32>::new(in_rate as usize, out_rate as usize, CHUNK, 2, rubato::FixedSync::Input).map_err(|e| anyhow!("no resampler: {e}"))?)
        };
        let (out_len, delay) = resampler.as_ref().map_or((0, 0), |r| (r.output_frames_max() * 2, r.output_delay()));
        Ok(Self {
            resampler,
            pending: Vec::with_capacity(CHUNK * 4),
            out_buf: vec![0.0; out_len],
            delay,
            in_frames: 0,
            out_frames: 0,
            ratio: f64::from(out_rate) / f64::from(in_rate),
        })
    }

    /// Interleaved stereo at the stream's rate.
    fn push(&mut self, stereo: &[f32], ring: &mut rtrb::Producer<f32>, stop: &AtomicBool) -> Result<()> {
        self.in_frames += (stereo.len() / 2) as u64;
        if self.resampler.is_none() {
            self.out_frames += (stereo.len() / 2) as u64;
            return write(ring, stereo, stop);
        }
        self.pending.extend_from_slice(stereo);
        while self.pending.len() >= CHUNK * 2 {
            self.run_chunk(CHUNK, ring, stop)?;
            self.pending.drain(..CHUNK * 2);
        }
        Ok(())
    }

    fn run_chunk(&mut self, frames: usize, ring: &mut rtrb::Producer<f32>, stop: &AtomicBool) -> Result<()> {
        let Some(resampler) = &mut self.resampler else { return Ok(()) };
        let mut input = [0.0f32; CHUNK * 2];
        input[..frames * 2].copy_from_slice(&self.pending[..frames * 2]);
        let adapter_in = rubato::audioadapter_buffers::direct::InterleavedSlice::new(&input[..], 2, CHUNK).map_err(|e| anyhow!("{e}"))?;
        let max = self.out_buf.len() / 2;
        let mut adapter_out = rubato::audioadapter_buffers::direct::InterleavedSlice::new_mut(&mut self.out_buf[..], 2, max).map_err(|e| anyhow!("{e}"))?;
        let indexing = rubato::Indexing { input_offset: 0, output_offset: 0, partial_len: (frames < CHUNK).then_some(frames), active_channels_mask: None };
        let (_, produced) = resampler.process_into_buffer(&adapter_in, &mut adapter_out, Some(&indexing)).map_err(|e| anyhow!("resampling: {e}"))?;
        let mut from = 0;
        if self.delay > 0 {
            let n = self.delay.min(produced);
            self.delay -= n;
            from = n;
        }
        // never more than the input is worth: the tail of the last chunk is the resampler's padding
        let expected = (self.in_frames as f64 * self.ratio).round() as u64;
        let room = expected.saturating_sub(self.out_frames) as usize;
        let to = produced.min(from + room);
        if to > from {
            self.out_frames += (to - from) as u64;
            write(ring, &self.out_buf[from * 2..to * 2], stop)?;
        }
        Ok(())
    }

    /// The end of the stream: push what the resampler still holds.
    fn finish(&mut self, ring: &mut rtrb::Producer<f32>, stop: &AtomicBool) -> Result<()> {
        if self.resampler.is_none() {
            return Ok(());
        }
        let rest = self.pending.len() / 2;
        if rest > 0 {
            self.run_chunk(rest, ring, stop)?;
            self.pending.clear();
        }
        // zeros push the delayed tail out
        let expected = (self.in_frames as f64 * self.ratio).round() as u64;
        let mut guard = 0;
        while self.out_frames < expected && guard < 16 {
            self.pending.clear();
            self.pending.resize(CHUNK * 2, 0.0);
            self.run_chunk(CHUNK, ring, stop)?;
            guard += 1;
        }
        self.pending.clear();
        Ok(())
    }
}

/// Put samples into the ring, waiting while it is full.
fn write(ring: &mut rtrb::Producer<f32>, mut samples: &[f32], stop: &AtomicBool) -> Result<()> {
    while !samples.is_empty() {
        if stop.load(Ordering::Relaxed) || ring.is_abandoned() {
            return Err(anyhow!("stopped"));
        }
        // whole frames only, so the callback never sees half of one
        let room = ring.slots() & !1;
        if room == 0 {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        let n = room.min(samples.len());
        let (done, _) = ring.push_partial_slice(&samples[..n]);
        samples = &samples[done.len()..];
    }
    Ok(())
}

/// Decode up to `frames` frames of `source` from `start_at` at `out_rate` (tests).
#[cfg(test)]
pub fn decode_some(source: Source, codec: Option<String>, start_at: f64, out_rate: u32, frames: usize) -> Result<(Ready, Vec<f32>)> {
    let (producer, mut consumer) = rtrb::RingBuffer::new(out_rate as usize * 2);
    let feed = Feed::start(source, codec, start_at, 0.0, Arc::new(AtomicU32::new(out_rate)), producer);
    let mut out = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while out.len() < frames * 2 && std::time::Instant::now() < deadline {
        if let Some(e) = feed.status.failed() {
            return Err(anyhow!(e.message));
        }
        match consumer.pop() {
            Ok(s) => out.push(s),
            Err(_) if feed.status.finished() => break,
            Err(_) => std::thread::sleep(Duration::from_millis(2)),
        }
    }
    let ready = feed.status.ready().ok_or_else(|| anyhow!("never ready"))?;
    Ok((ready, out))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::Arc;

    /// A WAV file: 16-bit stereo at `rate`, a 440 Hz sine on the left and its frame number
    /// (scaled) on the right.
    pub fn wav(rate: u32, secs: f64) -> Vec<u8> {
        let frames = (f64::from(rate) * secs) as u32;
        let mut out = Vec::new();
        let data_len = frames * 4;
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * 4).to_le_bytes());
        out.extend_from_slice(&4u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            let s = ((f64::from(i) * 440.0 * std::f64::consts::TAU / f64::from(rate)).sin() * 16000.0) as i16;
            out.extend_from_slice(&s.to_le_bytes());
            out.extend_from_slice(&((i % 30000) as i16).to_le_bytes());
        }
        out
    }

    /// An AAC-LC packet in stereo.
    const SILENCE: [u8; 9] = [0x21, 0x00, 0x49, 0x90, 0x02, 0x19, 0x00, 0x23, 0x80];

    /// An MP4 file with `packets` packets of silence, 9 bytes each at its end, as HE-AAC comes: the container
    /// names 44.1 kHz, and the core has half of that (1024 frames a packet).
    pub fn he_aac(packets: u32) -> Vec<u8> {
        mp4(packets, SILENCE.len(), true, false)
    }

    /// As above with packets of so many bytes, also as AAC-LC, and with its index behind the packets.
    pub fn mp4(packets: u32, size: usize, is_he: bool, is_index_last: bool) -> Vec<u8> {
        fn atom(name: &[u8], body: &[&[u8]]) -> Vec<u8> {
            let body = body.concat();
            [&(body.len() as u32 + 8).to_be_bytes(), name, &body].concat()
        }
        /// The words of an atom, after its version and flags.
        fn table(name: &[u8], words: &[u32]) -> Vec<u8> {
            atom(name, &[&[0; 4], &words.iter().flat_map(|word| word.to_be_bytes()).collect::<Vec<_>>()])
        }
        let frames = if is_he { 2048 } else { 1024 };
        let duration = packets * frames;
        // AAC-LC in stereo, 22,050 or 44,100 Hz
        let [core, stereo] = if is_he { [0x13, 0x90] } else { [0x12, 0x10] };
        let descriptor = [0x03, 25, 0, 1, 0, 0x04, 17, 0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x05, 2, core, stereo, 0x06, 1, 2];
        let sound = [&[0, 0, 0, 0, 0, 0, 0, 1][..], &[0; 8], &[0, 2, 0, 16, 0, 0, 0, 0], &(44_100_u32 << 16).to_be_bytes()].concat();
        let mp4a = atom(b"mp4a", &[&sound, &atom(b"esds", &[&[0; 4], &descriptor])]);
        let kind = atom(b"ftyp", &[b"M4A \0\0\0\0M4A mp42"]);
        let index = |place: u32| {
            let samples = atom(
                b"stbl",
                &[
                    &atom(b"stsd", &[&[0, 0, 0, 0, 0, 0, 0, 1], &mp4a]),
                    &table(b"stts", &[1, packets, frames]),
                    &table(b"stsc", &[1, 1, packets, 1]),
                    &table(b"stsz", &[size as u32, packets]),
                    &table(b"stco", &[1, place]),
                ],
            );
            let handler = table(b"hdlr", &[0, u32::from_be_bytes(*b"soun"), 0, 0, 0, 0]);
            let media = atom(b"mdia", &[&table(b"mdhd", &[0, 0, 44_100, duration, 0]), &handler, &atom(b"minf", &[&table(b"smhd", &[0]), &samples])]);
            let mut track = [0; 20];
            (track[2], track[4]) = (1, duration);
            let mut movie = [0; 24];
            (movie[2], movie[3], movie[4], movie[5], movie[23]) = (44_100, duration, 0x1_0000, 0x100_0000, 2);
            atom(b"moov", &[&table(b"mvhd", &movie), &atom(b"trak", &[&table(b"tkhd", &track), &media])])
        };
        let mut packet = SILENCE.to_vec();
        packet.resize(size, 0);
        let sound = atom(b"mdat", &[&packet.repeat(packets as usize)]);
        if is_index_last {
            let place = kind.len() + 8;
            return [kind, sound, index(place as u32)].concat();
        }
        let place = kind.len() + index(0).len() + 8;
        [kind, index(place as u32), sound].concat()
    }

    /// A FLAC file with `blocks` blocks of 4096 frames in stereo at 44.1 kHz, 16 bits and not compressed.
    fn flac(blocks: u8) -> Vec<u8> {
        fn crc(bytes: &[u8], polynomial: u16, bits: u32) -> u16 {
            let top = 1 << (bits - 1);
            bytes.iter().fold(0, |sum, &byte| {
                (0..8).fold(sum ^ (u16::from(byte) << (bits - 8)), |sum, _| if sum & top == 0 { sum << 1 } else { (sum << 1) ^ polynomial })
            }) & (u16::MAX >> (16 - bits))
        }
        let frames = u32::from(blocks) * 4096;
        let mut out = b"fLaC\x80\0\0\x22\x10\0\x10\0\0\0\0\0\0\0".to_vec();
        // 20 bits of rate, 3 of channels less one, 5 of bits less one, 36 of frames
        out.extend_from_slice(&((44_100_u64 << 44) | (1 << 41) | (15 << 36) | u64::from(frames)).to_be_bytes());
        out.extend_from_slice(&[0; 16]);
        for block in 0..blocks {
            assert!(block < 128, "a number of one byte");
            let mut frame = vec![0xff, 0xf8, 0xc9, 0x18, block];
            frame.push(crc(&frame, 0x07, 8) as u8);
            for _ in 0..2 {
                frame.push(0x02);
                frame.extend((0..4096_u16).flat_map(|i| ((i % 100) * 100).to_be_bytes()));
            }
            frame.extend_from_slice(&crc(&frame, 0x8005, 16).to_be_bytes());
            out.extend(frame);
        }
        out
    }

    fn served(data: &[u8]) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        super::super::stream::tests::serve(Arc::new(data.to_vec()), true)
    }

    /// The frames of all packets, and how many of those there are.
    fn read_through(source: &Source, codec: &str) -> Result<(usize, usize)> {
        let (mut frames, mut packets) = (0, 0);
        read_all(source, Some(codec), &Halt::default(), &mut |piece| {
            frames += piece.stereo.len() / 2;
            packets += usize::from(!piece.stereo.is_empty());
            true
        })?;
        Ok((frames, packets))
    }

    #[test]
    fn a_whole_stream_is_fetched_only_once() {
        use super::super::stream::{AHEAD, BEHIND};
        // Nobody can go back to the start of these without another request. An MP4 file can be jumped through before
        // it is read, so it must not fit in the window.
        let files = [
            ("HE-AAC", "MP4A.40.5", mp4(3000, 2000, true, false), (3000 * 1024, 3000), AHEAD + BEHIND),
            ("AAC-LC", "MP4A.40.2", mp4(3000, 2000, false, false), (3000 * 1024, 3000), AHEAD + BEHIND),
            ("FLAC", "FLAC", flac(120), (120 * 4096, 120), 3 * BEHIND / 2),
        ];
        for (name, codec, file, expected, least) in files {
            assert!(file.len() > least, "{name}: {}", file.len());
            let (url, requests) = served(&file);
            assert_eq!(read_through(&Source::File(url), codec).unwrap(), expected, "{name}");
            assert_eq!(requests.load(Ordering::Relaxed), 1, "{name}");
        }

        let file = mp4(3000, 1000, false, false);
        let sound = file.len() - 3_000_000;
        let parts = [&file[..sound], &file[sound..sound + 1_500_000], &file[sound + 1_500_000..]].map(served);
        let [init, media @ ..] = parts.each_ref().map(|(url, _)| url.clone());
        let segments = Source::Segments { init, media: media.into(), starts: vec![0.0, 34.8] };
        assert_eq!(read_through(&segments, "MP4A.40.2").unwrap(), (3000 * 1024, 3000));
        assert_eq!(parts.each_ref().map(|(_, requests)| requests.load(Ordering::Relaxed)), [1; 3]);

        let (url, requests) = served(&[7; 5000]);
        assert!(read_through(&Source::File(url), "MP4A.40.5").is_err());
        assert_eq!(requests.load(Ordering::Relaxed), 1, "what is no music");
    }

    #[test]
    fn a_file_with_its_index_at_the_end_is_read_too() {
        let (url, _) = served(&mp4(3000, 1000, true, true));
        assert_eq!(read_through(&Source::File(url), "MP4A.40.5").unwrap(), (3000 * 1024, 3000));
    }

    #[test]
    fn both_tries_share_the_bytes() {
        let source = Source::File(served(&mp4(3000, 1000, true, true)).0);
        let left = Arc::new(AtomicU64::new(MOST_BYTES));
        let (reader, hint, _) = locate(&source, None, 0.0, |plan| {
            let inner = StreamReader::start_aside(plan);
            inner.ready()?;
            Ok(Box::new(Bounded { inner, may_seek: true, left: left.clone(), until: Instant::now() + PATIENCE, waited: Arc::default() }))
        })
        .unwrap();
        let mut song = Song::open(reader, &hint).unwrap();
        while !matches!(song.next().unwrap(), Next::End) {}
        let of_the_second = MOST_BYTES - left.load(Ordering::Relaxed);

        let read = |bytes| read_within(&source, None, &Halt::default(), bytes, PATIENCE, &mut |_| true);
        assert!(read(of_the_second + 1).is_err());
        assert!(read(of_the_second + 100_000).is_ok());
    }

    #[test]
    fn both_tries_share_the_time() {
        use std::io::{Read as _, Write as _};
        let (file, listener) = (mp4(200, 1000, true, true), std::net::TcpListener::bind("127.0.0.1:0").unwrap());
        let source = Source::File(format!("http://127.0.0.1:{}/t", listener.local_addr().unwrap().port()));
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let _ = s.read(&mut [0; 4096]);
                std::thread::sleep(Duration::from_millis(600));
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", file.len()).as_bytes());
                let _ = s.write_all(&file);
            }
        });
        let read = |time, worked: &mut Duration| {
            read_within(&source, None, &Halt::default(), MOST_BYTES, time, &mut |piece| {
                *worked += piece.worked;
                true
            })
        };
        let mut worked = Duration::ZERO;
        assert!(read(Duration::from_secs(1), &mut worked).is_err());
        let began = Instant::now();
        read(PATIENCE, &mut worked).unwrap();
        // neither wait for the server is work
        assert!(began.elapsed() - worked >= Duration::from_millis(1100), "{worked:?} of {:?}", began.elapsed());
    }

    #[test]
    fn all_packets_come_with_their_own_rate() {
        let (url, _) = super::super::stream::tests::serve(Arc::new(he_aac(216)), true);
        let source = Source::File(url);
        assert_eq!(decode_some(source.clone(), None, 0.0, 44_100, 100).unwrap().0.rate, 44_100);
        let mut packets = Vec::new();
        read_all(&source, Some("MP4A.40.5"), &Halt::default(), &mut |piece| {
            packets.push((piece.rate, piece.stereo.len()));
            true
        })
        .unwrap();
        assert_eq!(packets, [(22_050, 2048); 216]);
    }

    #[test]
    fn decodes_a_stream_from_the_start_and_from_the_middle() {
        let (url, _) = super::super::stream::tests::serve(Arc::new(wav(48_000, 6.0)), true);
        let (ready, pcm) = decode_some(Source::File(url.clone()), None, 0.0, 48_000, 48_000).unwrap();
        assert!((ready.duration - 6.0).abs() < 0.01, "{}", ready.duration);
        assert_eq!(ready.start, 0.0);
        assert_eq!(pcm.len(), 96_000);
        // the right channel counts the frames: no frame lost or doubled
        assert!((pcm[2 * 1000 + 1] * 32768.0 - 1000.0).abs() < 1.0);

        let (ready, pcm) = decode_some(Source::File(url), None, 4.0, 48_000, 1000).unwrap();
        assert!((ready.start - 4.0).abs() < 0.01, "{}", ready.start);
        let first = (pcm[1] * 32768.0).round() as i64;
        assert!((first - (4 * 48_000) % 30_000).abs() <= 1, "{first}");
    }

    /// The values of `wav`, worked out from its samples.
    fn loudness_of(wav: &[u8]) -> Vec<u8> {
        let samples: Vec<f64> = wav[44..].as_chunks().0.iter().map(|&b| f64::from(i16::from_le_bytes(b)) / 32768.0).collect();
        samples.as_chunks::<882>().0.iter().map(|w| crate::envelope::value((w.iter().map(|s| s * s).sum::<f64>() / 882.0).sqrt() as f32)).collect()
    }

    /// Plays `source` to its end; the engine looks for pieces all the time, or only then.
    pub fn pieces(source: Source, start_at: f64, out_rate: u32, is_quick: bool) -> Vec<(f64, Vec<u8>)> {
        let (producer, mut consumer) = rtrb::RingBuffer::new(out_rate as usize);
        let feed = Feed::start(source, None, start_at, 0.0, Arc::new(AtomicU32::new(out_rate)), producer);
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let mut pieces = Vec::new();
        loop {
            assert!(std::time::Instant::now() < deadline && feed.status.failed().is_none());
            let is_over = feed.status.finished();
            match consumer.pop() {
                Ok(_) => {}
                Err(_) if is_over => break,
                Err(_) => std::thread::sleep(Duration::from_millis(1)),
            }
            if is_quick {
                pieces.extend(feed.status.take_measured());
            }
        }
        pieces.extend(feed.status.take_measured());
        pieces
    }

    #[test]
    fn the_decoder_measures_what_it_decodes() {
        let data = wav(44_100, 3.0);
        let expected = loudness_of(&data);
        assert_eq!(expected.len(), 300);
        let (url, _) = super::super::stream::tests::serve(Arc::new(data), true);

        // the values are those of the song, whatever the output's rate
        for out_rate in [44_100, 48_000] {
            let pieces = pieces(Source::File(url.clone()), 0.0, out_rate, true);
            assert!(pieces.len() >= 3, "at {out_rate} Hz: {}", pieces.len());
            let mut at = 0;
            for (i, (from, values)) in pieces.iter().enumerate() {
                assert!((from * 100.0 - at as f64).abs() < 1e-6, "piece {i} at {from}");
                assert!(values.len() >= 100 || i + 1 == pieces.len(), "piece {i}: {}", values.len());
                assert!(values.iter().zip(&expected[at..]).all(|(a, b)| a.abs_diff(*b) <= 1), "piece {i}");
                at += values.len();
            }
            assert_eq!(at, 300);
        }

        let from_the_middle = pieces(Source::File(url), 1.5, 44_100, true);
        let (from, _) = from_the_middle[0];
        assert!((from - 1.5).abs() <= 0.01, "{from}");
        let values: Vec<u8> = from_the_middle.into_iter().flat_map(|(_, values)| values).collect();
        assert_eq!(values.len(), 150);
        assert!(values.iter().zip(&expected[150..]).all(|(a, b)| a.abs_diff(*b) <= 1));
    }

    #[test]
    fn pieces_nobody_takes_become_one() {
        let (url, _) = super::super::stream::tests::serve(Arc::new(wav(44_100, 5.0)), true);
        let pieces = pieces(Source::File(url), 0.0, 44_100, false);
        assert_eq!(pieces.iter().map(|(from, values)| (*from, values.len())).collect::<Vec<_>>(), [(0.0, 500)]);
    }

    #[test]
    fn the_meter_goes_by_the_rate_of_the_packets() {
        let packets = |meter: &mut Option<Meter>, rate: u32, frames: usize, sample: f32| {
            for packet in vec![sample; frames * 2].chunks(2048) {
                measure(meter, rate, 0.0, packet);
            }
        };
        let mut meter = None;
        packets(&mut meter, 22_050, 220_500, 1.0);
        let (from, values) = meter.as_mut().and_then(Meter::take).expect("values");
        assert_eq!((from, values.len()), (0.0, 1000));
        assert!(values.iter().all(|&v| v == 255));

        // the change comes 5.004 s into the song, inside a value
        let mut meter = None;
        packets(&mut meter, 22_050, 110_338, 0.0);
        packets(&mut meter, 44_100, 220_324, 1.0);
        let (from, values) = meter.as_mut().and_then(Meter::take).expect("values");
        assert_eq!((from, values.len()), (0.0, 1000));
        assert_eq!(values.iter().position(|&v| v > 1), Some(500));
        assert!(values[501..].iter().all(|&v| v == 255));
    }

    /// Sends `head`, and then `again` for ever with this pause after each.
    fn endless(head: Vec<u8>, again: Vec<u8>, pause: Duration) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/t", listener.local_addr().unwrap().port());
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let (head, again) = (head.clone(), again.clone());
                std::thread::spawn(move || {
                    let _ = s.read(&mut [0; 4096]);
                    let mut sent = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9000000000000\r\n\r\n").and_then(|()| s.write_all(&head));
                    while sent.is_ok() {
                        std::thread::sleep(pause);
                        sent = s.write_all(&again);
                    }
                });
            }
        });
        url
    }

    /// The head of a WAV file that says it is 4 GB long.
    fn endless_wav() -> Vec<u8> {
        let mut head = wav(44_100, 0.0);
        head[4..8].copy_from_slice(&0xffff_fff0_u32.to_le_bytes());
        head[40..44].copy_from_slice(&0xffff_ff00_u32.to_le_bytes());
        head
    }

    #[test]
    fn all_packets_of_a_file_or_of_segments_are_read() {
        let data = wav(44_100, 3.0);
        let serve = |data: &[u8]| super::super::stream::tests::serve(Arc::new(data.to_vec()), true).0;
        let (init, rest) = data.split_at(44);
        let (first, second) = rest.split_at(200_000);
        let segments = Source::Segments { init: serve(init), media: vec![serve(first), serve(second)], starts: vec![0.0, 1.13] };
        for source in [Source::File(serve(&data)), segments] {
            let (mut samples, mut rates) = (Vec::new(), Vec::new());
            read_all(&source, None, &Halt::default(), &mut |piece| {
                samples.extend_from_slice(piece.stereo);
                rates.push(piece.rate);
                true
            })
            .unwrap();
            assert_eq!(samples.len(), 3 * 2 * 44_100, "{source:?}");
            assert!((samples[2 * 1000 + 1] * 32768.0 - 1000.0).abs() < 1.0);
            assert!(rates.iter().all(|&rate| rate == 44_100));

            let mut calls = 0;
            read_all(&source, None, &Halt::default(), &mut |_| {
                calls += 1;
                calls < 3
            })
            .unwrap();
            assert_eq!(calls, 3);
        }
    }

    #[test]
    fn skipping_on_a_dead_connection_leads_to_a_new_one() {
        use super::super::stream::tests::{hush, replaced};
        const CASE: &str = "OXYTIDE_TEST_SKIPPING";
        const CASES: [&str; 4] = ["file", "file that began", "segments", "segments that began"];
        let Ok(case) = std::env::var(CASE) else {
            // other tests replace the client too, so each case has a process of its own
            let run = |case| {
                let mut test = std::process::Command::new(std::env::current_exe().unwrap());
                test.args(["--exact", "audio::decode::tests::skipping_on_a_dead_connection_leads_to_a_new_one"]).env(CASE, case);
                test.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap()
            };
            for (case, run) in CASES.map(|case| (case, run(case))) {
                let output = run.wait_with_output().unwrap();
                let said = String::from_utf8_lossy(&output.stdout);
                assert!(output.status.success() && said.contains("1 passed"), "{case}: {said}");
            }
            return;
        };
        let (url, ..) = hush(case.ends_with("began").then(|| (1_000_000, vec![0; 1000])));
        let source = if case.starts_with("file") { Source::File(url) } else { Source::Segments { init: url, media: vec![], starts: vec![] } };
        let began = Instant::now();
        while replaced() == 0 {
            assert!(began.elapsed() < Duration::from_secs(20), "still the first client");
            let (producer, _consumer) = rtrb::RingBuffer::new(1000);
            let skipped = Feed::start(source.clone(), None, 0.0, 10.0, Arc::new(AtomicU32::new(44_100)), producer);
            std::thread::sleep(Duration::from_millis(500));
            drop(skipped);
        }
    }

    #[test]
    fn waiting_for_the_server_is_no_work() {
        let data = wav(44_100, 1.0);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/t", listener.local_addr().unwrap().port());
        std::thread::spawn(move || {
            use std::io::{Read as _, Write as _};
            let (mut s, _) = listener.accept().unwrap();
            let _ = s.read(&mut [0; 4096]);
            std::thread::sleep(Duration::from_millis(500));
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", data.len()).as_bytes());
            let _ = s.write_all(&data[..100_000]);
            std::thread::sleep(Duration::from_millis(500));
            let _ = s.write_all(&data[100_000..]);
        });
        let began = std::time::Instant::now();
        let mut worked = Duration::ZERO;
        read_all(&Source::File(url), None, &Halt::default(), &mut |piece| {
            worked += piece.worked;
            true
        })
        .unwrap();
        assert!(worked > Duration::ZERO);
        // more than either pause alone; the first bytes may be decoded during the second one
        assert!(began.elapsed() - worked >= Duration::from_millis(600), "{worked:?} of {:?}", began.elapsed());
    }

    #[test]
    fn a_stream_without_an_end_is_given_up() {
        let fast = Source::File(endless(endless_wav(), vec![0; 64 * 1024], Duration::ZERO));
        let mut frames = 0;
        let read = read_within(&fast, None, &Halt::default(), 1_000_000, PATIENCE, &mut |piece| {
            frames += piece.stereo.len() / 2;
            true
        });
        assert!(read.is_err());
        assert!((200_000..=250_000).contains(&frames), "{frames}");

        // the bytes keep coming, so nothing else would call it stalled
        let slow = Source::File(endless(endless_wav(), vec![0; 100], Duration::from_millis(50)));
        let began = Instant::now();
        let read = read_within(&slow, None, &Halt::default(), MOST_BYTES, Duration::from_secs(1), &mut |_| began.elapsed() < Duration::from_secs(20));
        assert!(read.is_err());
        assert!(began.elapsed() >= Duration::from_secs(1), "{:?}", began.elapsed());
    }

    #[test]
    fn damaged_packets_are_told_too() {
        // ADTS: AAC-LC at 44.1 kHz in stereo, a frame of silence (16 bytes) and one of nonsense (207 bytes) in turn
        let mut frames = [&[0xff, 0xf1, 0x50, 0x80, 0x02, 0x1f, 0xfc][..], &SILENCE, &[0xff, 0xf1, 0x50, 0x80, 0x19, 0xff, 0xfc]].concat();
        frames.resize(16 + 207, 0);
        let (url, _) = super::super::stream::tests::serve(Arc::new(frames.repeat(50)), true);
        let mut lengths = Vec::new();
        read_all(&Source::File(url), Some("MP4A.40.2"), &Halt::default(), &mut |piece| {
            lengths.push(piece.stereo.len());
            true
        })
        .unwrap();
        assert_eq!(lengths, [2048, 0].repeat(50));
    }

    #[test]
    fn a_stopped_reader_of_all_packets_fails() {
        let (url, _) = super::super::stream::tests::serve(Arc::new(wav(44_100, 3.0)), true);
        let halt = Halt::default();
        let mut calls = 0;
        let read = read_all(&Source::File(url), None, &halt, &mut |_| {
            calls += 1;
            halt.stop();
            true
        });
        assert!(read.is_err());
        assert_eq!(calls, 1);

        let (silent, ..) = super::super::stream::tests::hush(None);
        let began = Instant::now();
        assert!(read_all(&Source::File(silent), None, &halt, &mut |_| true).is_err());
        assert!(began.elapsed() < Duration::from_secs(4), "{:?}", began.elapsed());
    }

    #[test]
    fn a_deck_that_has_decoded_everything_needs_no_more() {
        // the decoder ends with the audio, long before the end of the file
        let mut data = wav(44_100, 0.5);
        data.extend_from_slice(b"LIST");
        data.extend_from_slice(&(8 * 1024 * 1024_u32).to_le_bytes());
        data.resize(data.len() + 8 * 1024 * 1024, 0);
        let (url, _) = super::super::stream::tests::serve(Arc::new(data), true);
        let (producer, _consumer) = rtrb::RingBuffer::new(100_000);
        let feed = Feed::start(Source::File(url), None, 0.0, 0.0, Arc::new(AtomicU32::new(44_100)), producer);
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while !feed.status.finished() {
            assert!(std::time::Instant::now() < deadline && feed.status.failed().is_none());
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(feed.status.ahead(), Some((0, true)));
    }

    #[test]
    fn resamples_to_the_output_rate_without_losing_length() {
        let (url, _) = super::super::stream::tests::serve(Arc::new(wav(44_100, 2.0)), true);
        let (ready, pcm) = decode_some(Source::File(url), None, 0.0, 48_000, 1_000_000).unwrap();
        assert!((ready.duration - 2.0).abs() < 0.01);
        // 2 s at 48 kHz, give or take a frame
        assert!((pcm.len() as i64 / 2 - 96_000).abs() <= 1, "{}", pcm.len() / 2);
        // the sine is still a sine of about the same level
        let peak = pcm.iter().step_by(2).fold(0f32, |m, s| m.max(s.abs()));
        assert!(peak > 0.4 && peak < 0.55, "{peak}");
    }
}
