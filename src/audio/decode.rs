//! The decoder of one deck: on a thread of its own, it reads the stream, decodes it, turns it into
//! stereo at the rate the engine picked for it and feeds it into the deck's ring buffer, about a
//! second ahead of what is heard. When the ring is full it waits; the output callback never waits
//! for it.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use rubato::Resampler as _;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CodecParameters, Decoder, DecoderOptions, CODEC_TYPE_AAC, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, Track};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use super::stream::{Plan, StreamReader, Stopper, Supply};
use super::stretch::Stretch;
use crate::envelope::{Meter, PER_SECOND};
use crate::manifest::Source;
use crate::transition::Tempo;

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
    /// Length of the song in seconds (0 if unknown), without what the encoder put before and after it.
    pub duration: f64,
    /// Where in the song the first frame of the ring is.
    pub start: f64,
    /// The stream's own sample rate, channels and bits per sample (lossless only).
    pub rate: u32,
    pub channels: u16,
    pub bits: Option<u32>,
    /// What is decoded of the stream has this rate: for HE-AAC, of which only the core is, usually half of `rate`.
    pub decoded_rate: u32,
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
    /// The loudness the engine has not taken yet, and the second of the song it begins at. One decoder's pieces follow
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

    #[cfg(test)]
    pub fn finish(&self) {
        self.finished.store(true, Ordering::Release);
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

    /// Whether the end of the stream has arrived; of a file on disk, never.
    pub fn has_end(&self) -> bool {
        self.0.stopper.lock().is_ok_and(|stopper| stopper.as_ref().is_some_and(Stopper::has_end))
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
    /// Decode `source` from `start_at` seconds, where `tempo` begins, into `ring` at `out_rate`.
    /// `known_duration` is the track length TIDAL gives, for streams that do not say. An `out_rate`
    /// of 0 is decided by the engine once the stream's own rate is known (see `Status::ready`): the
    /// decoder waits for it.
    pub fn start(source: Source, codec: Option<String>, start_at: f64, known_duration: f64, tempo: Tempo, out_rate: Arc<AtomicU32>, ring: rtrb::Producer<f32>) -> Self {
        let status = Arc::new(Status::default());
        let halt = Halt::default();
        let (st, halted) = (status.clone(), halt.clone());
        let thread = std::thread::Builder::new()
            .name("oxytide-decode".into())
            .spawn(move || {
                let mut job = Job { halt: halted, ring, out_rate };
                if let Err(e) = job.run(&source, codec.as_deref(), start_at, known_duration, tempo, &st) {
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

/// Notes the beginning of an MP4 file's index as it passes: a look ahead would cost a file that has it at its end
/// more requests.
struct Listening {
    inner: Box<dyn MediaSource>,
    pos: u64,
    /// Where the box begins that is waited for.
    from: u64,
    index: Arc<Mutex<Vec<u8>>>,
}

impl Listening {
    /// The edit list comes before everything that grows with the length of the song.
    const MOST: usize = 4096;

    fn note(&mut self, bytes: &[u8]) {
        let mut index = self.index.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let next = self.from.saturating_add(index.len() as u64);
            let Some(new) = next.checked_sub(self.pos).and_then(|at| bytes.get(usize::try_from(at).ok()?..)) else { return };
            // the size and the name; a size of 1 stands for a longer one behind them
            let wanted = match index.first_chunk() {
                _ if index.get(4..8) == Some(b"moov") => Self::MOST,
                Some([0, 0, 0, 1]) => 16,
                _ => 8,
            };
            let missing = wanted - index.len();
            index.extend_from_slice(&new[..new.len().min(missing)]);
            if index.len() < wanted || wanted == Self::MOST {
                return;
            }
            let length = match u32::from_be_bytes([index[0], index[1], index[2], index[3]]) {
                _ if index[4..8] == *b"moov" => continue,
                1 if wanted == 8 => continue,
                1 => u64::from_be_bytes(std::array::from_fn(|i| index[8 + i])),
                length => length.into(),
            };
            // nothing comes after a box without a length
            self.from = if length < 8 { u64::MAX } else { self.from.saturating_add(length) };
            index.clear();
        }
    }
}

impl std::io::Read for Listening {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(out)?;
        self.note(&out[..n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl std::io::Seek for Listening {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.pos = self.inner.seek(to)?;
        Ok(self.pos)
    }
}

impl MediaSource for Listening {
    fn is_seekable(&self) -> bool {
        self.inner.is_seekable()
    }

    fn byte_len(&self) -> Option<u64> {
        self.inner.byte_len()
    }
}

/// What the first box of this name in `boxes` holds, as far as it is there.
fn find_box<'a>(mut boxes: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    loop {
        let (size, rest) = boxes.split_first_chunk::<4>()?;
        let (found, body) = rest.split_first_chunk::<4>()?;
        let length = (u32::from_be_bytes(*size) as usize).checked_sub(8)?;
        if found == name {
            return Some(body.get(..length).unwrap_or(body));
        }
        boxes = body.get(length..)?;
    }
}

/// The part of an MP4 file's first track that is the song. Symphonia reads the edit list, but neither uses it nor
/// hands it on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Edit {
    /// In the time base of the track.
    start: u64,
    /// In that of the movie; `None` if another part of the file follows.
    length: Option<u64>,
}

impl Edit {
    fn find(index: &[u8]) -> Option<Self> {
        let edits = [b"moov", b"trak", b"edts", b"elst"].into_iter().try_fold(index, find_box)?;
        let ([version, _, _, _], edits) = edits.split_first_chunk()?;
        let (count, edits) = edits.split_first_chunk()?;
        let count = u32::from_be_bytes(*count) as usize;
        // each has a length, a start and a speed
        let read = |edit: &[u8]| -> Option<(u64, i64)> {
            Some(match version {
                1 => (u64::from_be_bytes(*edit.first_chunk()?), i64::from_be_bytes(*edit.get(8..)?.first_chunk()?)),
                _ => (u32::from_be_bytes(*edit.first_chunk()?).into(), i32::from_be_bytes(*edit.get(4..)?.first_chunk()?).into()),
            })
        };
        // -1 is a pause
        let mut edits = edits.chunks(if *version == 1 { 20 } else { 12 }).take(count).map_while(read).filter(|&(_, start)| start != -1);
        let (length, start) = edits.next()?;
        Some(Self { start: start.try_into().ok()?, length: edits.next().is_none().then_some(length) })
    }
}

/// How many units of the movie's time make a second.
fn movie_scale(index: &[u8]) -> Option<u32> {
    let movie = [b"moov", b"mvhd"].into_iter().try_fold(index, find_box)?;
    // two dates come before it
    let at = if *movie.first()? == 1 { 20 } else { 12 };
    movie.get(at..)?.first_chunk().map(|scale| u32::from_be_bytes(*scale)).filter(|&scale| scale > 0)
}

/// The rate at which AAC is decoded here: for HE-AAC that of its core.
fn core_rate(params: &CodecParameters) -> Option<u32> {
    const RATES: [u32; 13] = [96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000, 7_350];
    if params.codec != CODEC_TYPE_AAC {
        return None;
    }
    let [first, second, ..] = **params.extra_data.as_ref()? else { return None };
    RATES.get(usize::from((first & 7) << 1 | second >> 7)).copied()
}

/// A track of an MP4 file may count in another rate than the one the container names.
fn seconds(params: &CodecParameters, time: u64) -> f64 {
    let Some(base) = params.time_base else { return time as f64 / f64::from(params.sample_rate.unwrap_or(1)) };
    let time = base.calc_time(time);
    time.seconds as f64 + time.frac
}

/// Seconds of the decoded sound before the song begins, and the second at which it ends if the file says so.
fn bounds(params: &CodecParameters, index: &[u8], known_duration: f64) -> (f64, Option<f64>) {
    /// What TIDAL's encoder puts first, for AAC-LC and for the core of HE-AAC.
    const USUAL: f64 = 2048.0;
    /// A whole HE-AAC decoder is late by so many frames of the core, and the edit list counts them. Symphonia
    /// decodes only the core, which is not late.
    const SPECTRAL_DELAY: f64 = 481.0;
    const MOST: f64 = 1.0;
    /// An encoder fills up the last packet and adds one or two for its own delay. A list that leaves out more than
    /// these frames is taken for a wrong one: a little silence is better than a song without its end.
    const MOST_PADDING: f64 = 4096.0;
    /// TIDAL names whole seconds. An end that comes sooner than this before them is that of a part of the song.
    const MOST_MISSING: f64 = 2.0;
    if params.codec != CODEC_TYPE_AAC {
        return (0.0, None);
    }
    let Some(rate) = params.sample_rate.filter(|&rate| rate > 0) else { return (0.0, None) };
    let core = core_rate(params).filter(|core| core * 2 == rate);
    let own_rate = f64::from(core.unwrap_or(rate));
    let late = if core.is_some() { SPECTRAL_DELAY / own_rate } else { 0.0 };

    let edit = Edit::find(index).map(|edit| (edit, seconds(params, edit.start)));
    let Some((edit, start, lead)) = edit.map(|(edit, start)| (edit, start, (start - late).max(0.0))).filter(|&(.., lead)| lead <= MOST) else {
        return (USUAL / own_rate, None);
    };
    let end = || {
        let tick = 1.0 / f64::from(movie_scale(index)?);
        let whole = seconds(params, params.n_frames.filter(|&frames| frames > 0)?);
        let end = start + edit.length? as f64 * tick;
        let padding = whole - end;
        let is_likely = (-tick..=MOST_PADDING / own_rate).contains(&padding);
        // the movie often counts in milliseconds, the track in frames
        let end = if padding <= tick { whole } else { end };
        Some(end - late).filter(|&end| is_likely && end > lead && end - lead >= known_duration - MOST_MISSING)
    };
    (lead, end())
}

/// The audio track of a stream, packet by packet.
struct Song {
    format: Box<dyn FormatReader>,
    track: Track,
    decoder: Box<dyn Decoder>,
    /// As the container names it, see `measure`.
    rate: u32,
    is_seekable: bool,
    /// Seconds the encoder put before the song.
    lead: f64,
    /// The second of the stream at which the song ends, if the file says so; the encoder's padding follows.
    end: Option<f64>,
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
    fn open(reader: Box<dyn MediaSource>, hint: &Hint, known_duration: f64) -> Result<Self> {
        let is_seekable = reader.is_seekable();
        let index = Arc::default();
        let reader = Listening { inner: reader, pos: 0, from: 0, index: Arc::clone(&index) };
        let mss = MediaSourceStream::new(Box::new(reader), MediaSourceStreamOptions::default());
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
        let (lead, end) = bounds(&track.codec_params, &index.lock().unwrap_or_else(PoisonError::into_inner), known_duration);
        Ok(Self { format, track, decoder, rate, is_seekable, lead, end, samples: None, stereo: Vec::new() })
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
    /// Interleaved; empty for a packet that gave no audio or came before the song.
    pub stereo: &'a [f32],
    /// How long it took, without the time spent waiting for the server.
    pub worked: Duration,
}

/// Calls `each` with every packet of `source` from where the song begins, until it says `false`. `known_duration` as in
/// `Feed::start`, so that both end a song at the same place.
pub fn read_all(source: &Source, codec: Option<&str>, known_duration: f64, halt: &Halt, each: &mut dyn FnMut(Piece) -> bool) -> Result<()> {
    read_within(source, codec, known_duration, halt, MOST_BYTES, PATIENCE, each)
}

fn read_within(source: &Source, codec: Option<&str>, known_duration: f64, halt: &Halt, bytes: u64, time: Duration, each: &mut dyn FnMut(Piece) -> bool) -> Result<()> {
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
        Song::open(reader, &hint, known_duration)
    };
    // symphonia goes through a whole MP4 file that can seek before it begins, and so would fetch it twice
    let mut song = match open(false) {
        Err(e) if matches!(source, Source::File(_)) && lacks_index(&e) => open(true)?,
        opened => opened?,
    };
    let mut part = Part::of(&song, song.lead, song.lead);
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
        if !each(Piece { rate, stereo: part.cut(rate, &song.stereo), worked }) || part.is_over(rate) {
            return Ok(());
        }
        began = Instant::now();
    }
}

/// What is wanted of a stream, in seconds of sound still to come.
struct Part {
    before: f64,
    wanted: f64,
}

impl Part {
    /// The song from the second `start` of the stream on, which comes after `before` seconds of sound.
    fn of(song: &Song, before: f64, start: f64) -> Self {
        Self { before, wanted: song.end.map_or(f64::INFINITY, |end| end - start) }
    }

    /// What of `stereo` belongs to it.
    fn cut<'a>(&mut self, rate: u32, stereo: &'a [f32]) -> &'a [f32] {
        let rate = f64::from(rate.max(1));
        let all = stereo.len() / 2;
        let from = ((self.before * rate).round() as usize).min(all);
        let frames = ((self.wanted * rate).round() as usize).min(all - from);
        self.before -= from as f64 / rate;
        self.wanted -= frames as f64 / rate;
        &stereo[from * 2..(from + frames) * 2]
    }

    fn is_over(&self, rate: u32) -> bool {
        self.wanted * f64::from(rate) < 0.5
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

    fn hand_on(&mut self, stereo: &[f32], out: &mut Output, status: &Status) -> Result<()> {
        out.push(stereo, &mut self.ring, &self.halt.0.stop)?;
        let waiting = self.ring.buffer().capacity() - self.ring.slots();
        status.filled.store((waiting / 2) as u64, Ordering::Relaxed);
        status.written.store(out.out_frames, Ordering::Relaxed);
        Ok(())
    }

    fn run(&mut self, source: &Source, codec: Option<&str>, start_at: f64, known_duration: f64, tempo: Tempo, status: &Status) -> Result<()> {
        let began = std::time::Instant::now();
        let (reader, hint, offset) = locate(source, codec, start_at, |plan| Ok(Box::new(self.open(plan, status)?)))?;
        log::debug!("stream open after {:?}", began.elapsed());
        let mut song = Song::open(reader, &hint, known_duration)?;
        let rate = song.rate;
        let length = song.track.codec_params.n_frames.filter(|&n| n > 0 && song.is_seekable).map(|n| seconds(&song.track.codec_params, n));
        let end = song.end.or(length);
        let duration = end.map_or(known_duration, |end| (end - song.lead).max(0.0));
        // In the time of the stream. A start beyond the end stays there and fails: a jam would load the song again and
        // again if it only ended.
        let last = end.map_or(f64::MAX, |end| end - 1.0 / f64::from(rate));
        let target = (start_at + song.lead).min(last).max(start_at).max(offset);
        // in the padding, where a seek would work
        if song.end.is_some_and(|end| target >= end) {
            return Err(anyhow!("seeking failed: the song ends before {start_at:.2} s"));
        }

        // to drop before the first frame heard, in whole frames
        let mut skip = ((target - offset) * f64::from(rate)).round() / f64::from(rate);
        let mut start = offset + skip;
        // a jump costs a request, and what the encoder put first is no reason for one
        if song.is_seekable && start_at - offset > 0.05 {
            let seeked = song
                .format
                .seek(SeekMode::Accurate, SeekTo::Time { time: Time::from(target), track_id: Some(song.track.id) })
                .map_err(|e| anyhow!("seeking failed: {e}"))?;
            song.decoder.reset();
            start = seconds(&song.track.codec_params, seeked.required_ts);
            skip = seconds(&song.track.codec_params, seeked.required_ts.saturating_sub(seeked.actual_ts));
        }
        let mut part = Part::of(&song, skip, start);
        let start = (start - song.lead).max(0.0);
        log::debug!("decoder ready after {:?} (at {start:.2} s)", began.elapsed());
        let params = &song.track.codec_params;
        let channels = params.channels.map_or(2, |c| u16::try_from(c.count()).unwrap_or(2));
        let bits = params.bits_per_sample.filter(|b| (1..=64).contains(b));
        let _ = status.ready.set(Ready { duration, start, rate, channels, bits, decoded_rate: core_rate(params).unwrap_or(rate) });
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
        let mut out: Option<(Output, Option<Stretch>)> = None;
        let mut stretched = Vec::new();
        let mut meter = None;
        loop {
            if self.stopped() {
                return Ok(());
            }
            let packet_rate = match song.next() {
                Ok(Next::Audio(rate)) => rate,
                Ok(Next::Nothing) => continue,
                Ok(Next::End) => break,
                Err(error) => {
                    // what has arrived is still to be heard
                    if let Some((out, Some(stretch))) = &mut out {
                        stretched.clear();
                        stretch.finish(&mut stretched);
                        self.hand_on(&stretched, out, status)?;
                    }
                    return Err(error);
                }
            };
            let stereo = part.cut(packet_rate, &song.stereo);
            let (out, stretch) = match &mut out {
                Some(out) => out,
                none => none.insert((Output::new(packet_rate, out_rate)?, (tempo != Tempo::SAME).then(|| Stretch::new(packet_rate, tempo)))),
            };
            let ready = match stretch {
                Some(stretch) => {
                    stretched.clear();
                    stretch.push(stereo, &mut stretched);
                    &stretched
                }
                None => stereo,
            };
            self.hand_on(ready, out, status)?;
            measure(&mut meter, packet_rate, start, stereo);
            if let Some(meter) = meter.as_mut().filter(|m| m.finished() >= PER_SECOND) {
                status.hand_over(meter);
            }
            if part.is_over(packet_rate) {
                break;
            }
        }
        if let Some(meter) = &mut meter {
            status.hand_over(meter);
        }
        if let Some((mut out, stretch)) = out {
            if let Some(mut stretch) = stretch {
                stretched.clear();
                stretch.finish(&mut stretched);
                self.hand_on(&stretched, &mut out, status)?;
            }
            out.finish(&mut self.ring, &self.halt.0.stop)?;
        }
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
    decode_known(source, codec, 0.0, start_at, out_rate, frames)
}

#[cfg(test)]
fn decode_known(source: Source, codec: Option<String>, known_duration: f64, start_at: f64, out_rate: u32, frames: usize) -> Result<(Ready, Vec<f32>)> {
    decode_at(source, codec, known_duration, start_at, Tempo::SAME, out_rate, frames)
}

#[cfg(test)]
fn decode_at(source: Source, codec: Option<String>, known_duration: f64, start_at: f64, tempo: Tempo, out_rate: u32, frames: usize) -> Result<(Ready, Vec<f32>)> {
    let (producer, mut consumer) = rtrb::RingBuffer::new(out_rate as usize * 2);
    let feed = Feed::start(source, codec, start_at, known_duration, tempo, Arc::new(AtomicU32::new(out_rate)), producer);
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

    /// AAC-LC in stereo at 44.1 kHz: 400 frames of a loud square wave, which begin with the frames of the packet
    /// after it.
    #[rustfmt::skip]
    const BURST: [u8; 187] = [
        0x21, 0x46, 0xcc, 0x81, 0xff, 0xff, 0xc6, 0x06, 0xbd, 0x7a, 0xf0, 0x3e, 0xff, 0x60, 0xfb, 0xfd, 0x83, 0xee, 0x86, 0x7d, 0xdb, 0x00, 0x00, 0x13,
        0x85, 0x10, 0x9c, 0x48, 0x64, 0xe2, 0xc9, 0x27, 0x2e, 0x59, 0x3a, 0x18, 0x22, 0x79, 0x2c, 0x61, 0x28, 0xb1, 0x88, 0x60, 0x6e, 0x10, 0x8e, 0x72,
        0x04, 0x21, 0x0a, 0xf0, 0x88, 0x2d, 0x52, 0xe8, 0x32, 0xb8, 0x11, 0x39, 0x53, 0x2c, 0x90, 0x6a, 0x2a, 0x41, 0x24, 0xde, 0x2e, 0x2a, 0xa6, 0xeb,
        0x41, 0x37, 0xc3, 0xd6, 0x84, 0x45, 0xa8, 0xeb, 0x22, 0x2f, 0x21, 0x39, 0x33, 0xc9, 0x23, 0x3e, 0x4b, 0xc8, 0xfa, 0x82, 0x2d, 0x80, 0x43, 0xd3,
        0x18, 0xb9, 0x96, 0x91, 0x3f, 0x0e, 0xf5, 0x22, 0x71, 0x53, 0xc5, 0x19, 0x47, 0xb6, 0xb2, 0x49, 0x38, 0x0b, 0xea, 0xfe, 0x5c, 0xfc, 0xac, 0x69,
        0xdb, 0xb4, 0x30, 0xbf, 0x93, 0x69, 0xea, 0x87, 0x51, 0x01, 0x1f, 0x9d, 0x73, 0x36, 0x0a, 0x92, 0x30, 0xa4, 0x91, 0x97, 0x18, 0x8b, 0x89, 0x69,
        0x4d, 0x25, 0x8f, 0xcf, 0x92, 0xc7, 0xc6, 0xc9, 0xa3, 0xba, 0x94, 0x49, 0x22, 0x25, 0x4a, 0x55, 0x06, 0x8d, 0xf1, 0x90, 0x81, 0x18, 0x18, 0x70,
        0xe1, 0xc0, 0xfb, 0xfd, 0x83, 0xef, 0xf6, 0x0f, 0xba, 0x19, 0xf7, 0x6c, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x38,
    ];
    /// The same for the core of HE-AAC, at 22,050 Hz.
    #[rustfmt::skip]
    const CORE_BURST: [u8; 221] = [
        0x21, 0x48, 0xcc, 0x80, 0x7f, 0xff, 0xff, 0xc6, 0x07, 0x37, 0xcd, 0xf3, 0x7c, 0x81, 0xf7, 0xfb, 0x03, 0xef, 0x7b, 0xf9, 0x0f, 0xbb, 0xec, 0x09,
        0xc2, 0x88, 0x4e, 0x24, 0x32, 0x71, 0x64, 0x93, 0x97, 0x2c, 0x9d, 0x0c, 0x11, 0x3c, 0x96, 0x30, 0x94, 0x58, 0xc4, 0x30, 0x37, 0x08, 0x47, 0x39,
        0x02, 0x13, 0xf0, 0x99, 0x82, 0x5d, 0x06, 0x57, 0x06, 0x7f, 0xfa, 0xff, 0xfa, 0xc9, 0x91, 0xa8, 0x9c, 0xa9, 0x96, 0x48, 0x35, 0x15, 0x20, 0x92,
        0x6f, 0x17, 0x15, 0x53, 0x75, 0xa0, 0x9b, 0xe1, 0xeb, 0x42, 0x22, 0xd4, 0x75, 0x91, 0x17, 0x90, 0x9c, 0x99, 0xe4, 0x91, 0x9f, 0x25, 0xe4, 0x7d,
        0x41, 0x16, 0xc0, 0x21, 0xe9, 0x8c, 0x5c, 0xcb, 0x48, 0x9f, 0x87, 0x7a, 0x91, 0x38, 0xa9, 0xe2, 0x8c, 0xa3, 0xdb, 0x59, 0x24, 0x9c, 0x05, 0xf5,
        0x7f, 0x2e, 0x7e, 0x56, 0x86, 0x17, 0xf2, 0x3a, 0x88, 0x08, 0xf7, 0x87, 0xd5, 0x7a, 0xbf, 0xae, 0x25, 0x50, 0x74, 0x33, 0xc7, 0xac, 0xb7, 0xc8,
        0xaa, 0x06, 0x6b, 0xe6, 0x0b, 0xac, 0x44, 0x03, 0x27, 0xf4, 0x84, 0x0f, 0x08, 0x84, 0x87, 0xfe, 0xf3, 0x05, 0x49, 0x18, 0x52, 0x48, 0xcb, 0x8c,
        0x45, 0xc4, 0xb4, 0xa6, 0x92, 0xc7, 0xe7, 0xc9, 0x63, 0xe3, 0x64, 0xd1, 0xdd, 0x4a, 0x24, 0x91, 0x12, 0xa5, 0x2a, 0x83, 0x46, 0xf8, 0xc8, 0x40,
        0xdc, 0x59, 0xcb, 0x44, 0x91, 0x03, 0xe3, 0x03, 0x91, 0xe4, 0x79, 0x1e, 0x40, 0xfb, 0xfd, 0x81, 0xf7, 0xbd, 0xfc, 0x87, 0xdd, 0xf6, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0xe0,
    ];
    const AFTER_BURST: [u8; 7] = [0x21, 0x40, 0x6c, 0x46, 0x08, 0xc1, 0xc0];

    /// 200 packets of silence with a burst that begins with the frames of packet 101. `edit`: the first frame that
    /// is part of the song, as the edit list has it.
    pub fn burst(is_he: bool, edit: Option<u32>) -> Vec<u8> {
        with_edits(is_he, &edits_of(is_he, edit))
    }

    /// The same with any `elst`.
    fn with_edits(is_he: bool, edits: &[u8]) -> Vec<u8> {
        file(&burst_packets(is_he), is_he, false, edits)
    }

    /// The length counts in the movie's time, the start in the track's.
    fn edits_of(is_he: bool, edit: Option<u32>) -> Vec<u8> {
        edit.map_or_else(Vec::new, |from| table(b"elst", &[1, in_movie_time(frames_of(is_he).saturating_sub(from)), from, 0x1_0000]))
    }

    /// The frames of all packets at the rate of the container.
    fn frames_of(is_he: bool) -> u32 {
        if is_he { 409_600 } else { 204_800 }
    }

    fn in_movie_time(frames: u32) -> u32 {
        (f64::from(frames) / 44.1).round() as u32
    }

    /// As `burst` with so many frames of the container after the song. The header counts them or, as the encoders do
    /// it, does not.
    pub fn padded(is_he: bool, from: u32, padding: u32, is_counted: bool) -> Vec<u8> {
        let end = frames_of(is_he) - padding;
        let file = with_edits(is_he, &table(b"elst", &[1, in_movie_time(end - from), from, 0x1_0000]));
        if is_counted { file } else { with_header(file, end) }
    }

    fn with_header(mut file: Vec<u8>, length: u32) -> Vec<u8> {
        // after the version, two dates and the scale
        let at = file.windows(4).position(|bytes| bytes == b"mdhd").unwrap() + 20;
        file[at..at + 4].copy_from_slice(&length.to_be_bytes());
        file
    }

    fn burst_packets(is_he: bool) -> Vec<&'static [u8]> {
        let mut packets = vec![&SILENCE[..]; 200];
        (packets[100], packets[101]) = (if is_he { &CORE_BURST[..] } else { &BURST }, &AFTER_BURST);
        packets
    }

    /// The same as a fragmented file: what comes before the fragments, and the two of them.
    pub fn burst_in_fragments(is_he: bool, edit: Option<u32>) -> [Vec<u8>; 3] {
        let frames = if is_he { 2048 } else { 1024 };
        let packets = burst_packets(is_he);
        let more = atom(b"mvex", &[&table(b"trex", &[1, 1, frames, 0, 0])]);
        let init = [atom(b"ftyp", &[b"iso6\0\0\0\0iso6mp41"]), index(&[], is_he, &edits_of(is_he, edit), 0, &more)].concat();
        let fragment = |n: u32| {
            let packets = &packets[n as usize * 100..][..100];
            let head = |to_sound: u32| {
                let sizes: Vec<u32> = [100, to_sound].into_iter().chain(packets.iter().map(|packet| packet.len() as u32)).collect();
                // with the place of the sound and the size of each packet; the place counts from the fragment on
                let run = flagged(b"trun", 0x0201, &sizes);
                let parts = [flagged(b"tfhd", 0x2_0000, &[1]), table(b"tfdt", &[n * 100 * frames]), run].concat();
                atom(b"moof", &[&table(b"mfhd", &[n + 1]), &atom(b"traf", &[&parts])])
            };
            let to_sound = head(0).len() as u32 + 8;
            [head(to_sound), atom(b"mdat", &[&packets.concat()])].concat()
        };
        [init, fragment(0), fragment(1)]
    }

    /// An MP4 file with `packets` packets of silence, 9 bytes each at its end, as HE-AAC comes: the container
    /// names 44.1 kHz, and the core has half of that (1024 frames a packet).
    pub fn he_aac(packets: u32) -> Vec<u8> {
        mp4(packets, SILENCE.len(), true, false)
    }

    /// As above with packets of so many bytes, also as AAC-LC, and with its index behind the packets. The song begins
    /// with the first of them.
    pub fn mp4(packets: u32, size: usize, is_he: bool, is_index_last: bool) -> Vec<u8> {
        let mut packet = SILENCE.to_vec();
        packet.resize(size, 0);
        file(&vec![&packet[..]; packets as usize], is_he, is_index_last, &table(b"elst", &[1, 1, 0, 0x1_0000]))
    }

    fn atom(name: &[u8], body: &[&[u8]]) -> Vec<u8> {
        let body = body.concat();
        [&(body.len() as u32 + 8).to_be_bytes(), name, &body].concat()
    }

    /// The words of an atom, after its version and flags.
    fn table(name: &[u8], words: &[u32]) -> Vec<u8> {
        flagged(name, 0, words)
    }

    fn flagged(name: &[u8], flags: u32, words: &[u32]) -> Vec<u8> {
        atom(name, &[&std::iter::once(&flags).chain(words).flat_map(|word| word.to_be_bytes()).collect::<Vec<_>>()])
    }

    fn file(packets: &[&[u8]], is_he: bool, is_index_last: bool, edits: &[u8]) -> Vec<u8> {
        let kind = atom(b"ftyp", &[b"M4A \0\0\0\0M4A mp42"]);
        let sound = atom(b"mdat", &[&packets.concat()]);
        let index = |place: usize| index(packets, is_he, edits, place as u32, &[]);
        if is_index_last {
            let place = kind.len() + 8;
            return [kind, sound, index(place)].concat();
        }
        let place = kind.len() + index(0).len() + 8;
        [kind, index(place), sound].concat()
    }

    /// Everything about the packets, which follow each other from `place` on, and `more`.
    fn index(packets: &[&[u8]], is_he: bool, edits: &[u8], place: u32, more: &[u8]) -> Vec<u8> {
        let frames = if is_he { 2048 } else { 1024 };
        let count = packets.len() as u32;
        let duration = count * frames;
        // AAC-LC in stereo, 22,050 or 44,100 Hz
        let [core, stereo] = if is_he { [0x13, 0x90] } else { [0x12, 0x10] };
        let descriptor = [0x03, 25, 0, 1, 0, 0x04, 17, 0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x05, 2, core, stereo, 0x06, 1, 2];
        let sound = [&[0, 0, 0, 0, 0, 0, 0, 1][..], &[0; 8], &[0, 2, 0, 16, 0, 0, 0, 0], &(44_100_u32 << 16).to_be_bytes()].concat();
        let mp4a = atom(b"mp4a", &[&sound, &atom(b"esds", &[&[0; 4], &descriptor])]);
        let sizes: Vec<u32> = [0, count].into_iter().chain(packets.iter().map(|packet| packet.len() as u32)).collect();
        let samples = if packets.is_empty() {
            [table(b"stts", &[0]), table(b"stsc", &[0]), table(b"stsz", &[0, 0]), table(b"stco", &[0])]
        } else {
            [table(b"stts", &[1, count, frames]), table(b"stsc", &[1, 1, count, 1]), table(b"stsz", &sizes), table(b"stco", &[1, place])]
        };
        let samples = atom(b"stbl", &[&atom(b"stsd", &[&[0, 0, 0, 0, 0, 0, 0, 1], &mp4a]), &samples.concat()]);
        let handler = table(b"hdlr", &[0, u32::from_be_bytes(*b"soun"), 0, 0, 0, 0]);
        let media = atom(b"mdia", &[&table(b"mdhd", &[0, 0, 44_100, duration, 0]), &handler, &atom(b"minf", &[&table(b"smhd", &[0]), &samples])]);
        let edits = if edits.is_empty() { Vec::new() } else { atom(b"edts", &[edits]) };
        let in_movie = (u64::from(duration) * 1000 / 44_100) as u32;
        let mut track = [0; 20];
        (track[2], track[4]) = (1, in_movie);
        let mut movie = [0; 24];
        (movie[2], movie[3], movie[4], movie[5], movie[23]) = (1000, in_movie, 0x1_0000, 0x100_0000, 2);
        atom(b"moov", &[&table(b"mvhd", &movie), &atom(b"trak", &[&table(b"tkhd", &track), &edits, &media]), more])
    }

    fn flac(blocks: u8) -> Vec<u8> {
        flac_of(blocks, |frame| (frame % 4096 % 100 * 100) as i16)
    }

    /// A FLAC file with `blocks` blocks of 4096 frames in stereo at 44.1 kHz, 16 bits and not compressed.
    pub fn flac_of(blocks: u8, sample: impl Fn(u32) -> i16) -> Vec<u8> {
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
                frame.extend((0..4096).flat_map(|i| sample(u32::from(block) * 4096 + i).to_be_bytes()));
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
        read_all(source, Some(codec), 0.0, &Halt::default(), &mut |piece| {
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
        let mut song = Song::open(reader, &hint, 0.0).unwrap();
        while !matches!(song.next().unwrap(), Next::End) {}
        let of_the_second = MOST_BYTES - left.load(Ordering::Relaxed);

        let read = |bytes| read_within(&source, None, 0.0, &Halt::default(), bytes, PATIENCE, &mut |_| true);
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
            read_within(&source, None, 0.0, &Halt::default(), MOST_BYTES, time, &mut |piece| {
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
        read_all(&source, Some("MP4A.40.5"), 0.0, &Halt::default(), &mut |piece| {
            packets.push((piece.rate, piece.stereo.len()));
            true
        })
        .unwrap();
        assert_eq!(packets, [(22_050, 2048); 216]);
    }

    #[test]
    fn a_song_begins_where_its_file_says() {
        const LEAD: usize = 5000;
        let play = |edit, start_at, out_rate| {
            let source = Source::File(served(&burst(false, Some(edit))).0);
            decode_some(source, None, start_at, out_rate, 300_000).unwrap()
        };
        let (_, whole) = play(0, 0.0, 44_100);
        let (ready, sound) = play(LEAD as u32, 0.0, 44_100);
        assert_eq!(ready.start, 0.0);
        assert!((ready.duration - (204_800 - LEAD) as f64 / 44_100.0).abs() < 1e-9, "{ready:?}");
        assert!(sound == whole[LEAD * 2..], "nothing else happens at the cut, and it is as long as it says");

        // whoever comes later hears the same at the same time
        for (out_rate, is_he) in [(44_100, false), (48_000, false), (44_100, true), (48_000, true)] {
            let edit = if is_he { 2 * (2500 + 481) } else { LEAD as u32 };
            let heard = [0.0, 0.02, 1.0].map(|start_at| {
                let source = Source::File(served(&burst(is_he, Some(edit))).0);
                let (ready, sound) = decode_some(source, None, start_at, out_rate, 300_000).unwrap();
                assert!((ready.start - start_at).abs() < 1e-4, "{ready:?}");
                start_at + sound.iter().step_by(2).position(|v| v.abs() > 0.2).unwrap() as f64 / f64::from(out_rate)
            });
            let expected = if is_he { f64::from(101 * 1024 - 2500) / 22_050.0 } else { (101 * 1024 - LEAD) as f64 / 44_100.0 };
            assert!((heard[0] - expected).abs() < 0.01, "{out_rate} Hz, HE {is_he}: {heard:?} and not {expected}");
            assert!(heard.iter().all(|place| (place - heard[0]).abs() < 1e-3), "{out_rate} Hz, HE {is_he}: {heard:?}");
        }

        let end = 204_800.0 / 44_100.0;
        for start_at in [end - LEAD as f64 / 44_100.0, end - 0.01] {
            let source = Source::File(served(&burst(false, Some(LEAD as u32))).0);
            assert!(decode_some(source, None, start_at, 44_100, 1).is_ok(), "at {start_at}");
        }
        for (name, file, end) in [("AAC-LC", burst(false, Some(LEAD as u32)), end), ("HE-AAC", burst(true, None), 2.0 * end), ("FLAC", flac(20), 81_920.0 / 44_100.0)] {
            for beyond in [0.1, 15.0] {
                let source = Source::File(served(&file).0);
                assert!(decode_some(source, None, end + beyond, 44_100, 1).is_err(), "{name}, {beyond} s beyond the end");
            }
        }
    }

    #[test]
    fn a_song_is_as_long_as_it_says() {
        let files = [("AAC-LC", burst(false, Some(5000))), ("HE-AAC", burst(true, Some(2 * (2500 + 481)))), ("HE-AAC without an edit list", burst(true, None)), ("FLAC", flac(50))];
        for (name, file) in files {
            for (start_at, out_rate) in [(0.0, 44_100), (0.0, 48_000), (1.5, 44_100), (1.5, 48_000)] {
                let (ready, sound) = decode_some(Source::File(served(&file).0), None, start_at, out_rate, 1_000_000).unwrap();
                let heard = sound.len() as f64 / 2.0 / f64::from(out_rate);
                assert!((heard - (ready.duration - start_at)).abs() < 1e-4, "{name} from {start_at} at {out_rate} Hz: {heard} s of {}", ready.duration);
            }
        }
    }

    /// The seconds told and those that came, and the sound.
    fn heard(file: &[u8], start_at: f64, out_rate: u32) -> (f64, f64, Vec<f32>) {
        let (ready, sound) = decode_some(Source::File(served(file).0), None, start_at, out_rate, 1_000_000).unwrap();
        (ready.duration, sound.len() as f64 / 2.0 / f64::from(out_rate), sound)
    }

    /// The seconds that `read_all` gives.
    fn read(file: &[u8]) -> f64 {
        read_known(file, 0.0)
    }

    fn read_known(file: &[u8], known_duration: f64) -> f64 {
        let mut seconds = 0.0;
        read_all(&Source::File(served(file).0), None, known_duration, &Halt::default(), &mut |piece| {
            seconds += piece.stereo.len() as f64 / 2.0 / f64::from(piece.rate);
            true
        })
        .unwrap();
        seconds
    }

    #[test]
    fn a_song_ends_where_its_file_says() {
        let (_, _, whole) = heard(&burst(false, Some(5000)), 0.0, 44_100);
        for (is_he, from) in [(false, 5000), (true, 2 * (2500 + 481))] {
            for (padding, is_counted) in [(434, false), (434, true), (1500, false), (3000, true)] {
                let name = format!("HE {is_he}, {padding} frames, counted {is_counted}");
                let file = padded(is_he, from, padding, is_counted);
                let length = f64::from(frames_of(is_he) - padding - from) / 44_100.0;
                for (start_at, out_rate) in [(0.0, 44_100), (0.0, 48_000), (1.5, 44_100)] {
                    let (told, came, sound) = heard(&file, start_at, out_rate);
                    // the movie counts in milliseconds
                    assert!((told - length).abs() < if is_counted { 1e-3 } else { 1e-9 }, "{name}: {told} s of {length}");
                    assert!((told - start_at - came).abs() < 1e-4, "{name} from {start_at} at {out_rate} Hz: {came} s of {told}");
                    if !is_he && start_at == 0.0 && out_rate == 44_100 {
                        assert!(sound == whole[..sound.len()], "{name}: nothing else happens at the cut");
                    }
                }
                assert!((read(&file) - length).abs() < 1.1e-3, "{name}: {} s are loaded", read(&file));
                let start = |at| decode_some(Source::File(served(&file).0), None, at, 44_100, 1);
                assert!(start(length - 0.01).is_ok(), "{name}");
                let end = f64::from(frames_of(is_he) - padding) / 44_100.0;
                assert!(start(end + 0.002).is_err(), "{name}: begins after the end");
            }
        }
    }

    #[test]
    fn a_song_in_segments_ends_there_too() {
        for (is_he, from) in [(false, 5000), (true, 2 * (2500 + 481))] {
            let all = frames_of(is_he);
            let play = |header: Option<u32>, start_at| {
                let [init, media @ ..] = burst_in_fragments(is_he, Some(from));
                let init = header.map_or(init.clone(), |length| with_header(init, length));
                let [init, first, second] = [&init, &media[0], &media[1]].map(|part| served(part).0);
                let source = Source::Segments { init, media: vec![first, second], starts: vec![0.0, f64::from(all / 2) / 44_100.0] };
                let (ready, sound) = decode_some(source, None, start_at, 44_100, 1_000_000).unwrap();
                (ready.duration, start_at + sound.len() as f64 / 2.0 / 44_100.0)
            };
            let length = f64::from(all - from) / 44_100.0;
            let late = if is_he { 481.0 / 22_050.0 } else { 0.0 };
            for start_at in [0.0, length - 1.0] {
                let (told, came) = play(Some(all), start_at);
                assert!((told - length).abs() < 1e-3 && (came - told).abs() < 1e-4, "HE {is_he} from {start_at}: up to {came} s of {told}, not {length}");
                // most name no length, and then there is nothing to compare the list with
                let (told, came) = play(None, start_at);
                assert!(told == 0.0 && (came - length - late).abs() < 1e-4, "HE {is_he} from {start_at}: up to {came} s of {told}, not {length}");
            }
        }
    }

    #[test]
    fn a_wrong_length_ends_no_song() {
        const FROM: u32 = 5000;
        let edits = |length| table(b"elst", &[1, length, FROM, 0x1_0000]);
        let all = in_movie_time(204_800 - FROM);
        let mut files = [0, 1, 1000, all / 2, all - 200, all + 3, all + 1000, u32::MAX].map(|length| (format!("{length} ms"), with_edits(false, &edits(length)))).to_vec();
        for length in [0, u64::from(u32::MAX) + 1, 1 << 63, u64::MAX] {
            let words = [1, (length >> 32) as u32, length as u32, 0, FROM, 0x1_0000];
            files.push((format!("version 1, {length} ms"), with_edits(false, &flagged(b"elst", 0x0100_0000, &words))));
        }
        let mut no_scale = with_edits(false, &edits(all - 30));
        let at = no_scale.windows(4).position(|bytes| bytes == b"mvhd").unwrap() + 16;
        no_scale[at..at + 4].fill(0);
        files.push(("a movie without a scale".into(), no_scale));
        for (name, file) in files {
            let (told, came, _) = heard(&file, 0.0, 44_100);
            let expected = f64::from(204_800 - FROM) / 44_100.0;
            assert!((told - expected).abs() < 1e-9 && (came - expected).abs() < 1e-9 && (read(&file) - expected).abs() < 1e-9, "{name}: {came} s of {told}, not {expected}");
        }

        for longer in [100, 5000] {
            let file = with_header(with_edits(false, &edits(all + longer)), 204_800 - 434);
            let expected = f64::from(204_800 - FROM) / 44_100.0;
            assert!((heard(&file, 0.0, 44_100).1 - expected).abs() < 1e-9 && (read(&file) - expected).abs() < 1e-9, "{longer} ms more than the file has");
        }

        // with no list, and with one that begins too late, the packets are all there is to go by
        for edit in [None, Some(44_101)] {
            let file = with_header(burst(false, edit), 204_800 - 434);
            let expected = f64::from(204_800 - 2048) / 44_100.0;
            assert!((heard(&file, 0.0, 44_100).1 - expected).abs() < 1e-9 && (read(&file) - expected).abs() < 1e-9, "{edit:?}");
        }
    }

    #[test]
    fn a_header_as_short_as_the_list_ends_no_song_that_is_longer() {
        const FROM: u32 = 5000;
        let whole = f64::from(204_800 - FROM) / 44_100.0;
        let play = |file: &[u8], known, start_at: f64| {
            let (_, sound) = decode_known(Source::File(served(file).0), None, known, start_at, 44_100, 1_000_000).unwrap();
            start_at + sound.len() as f64 / 2.0 / 44_100.0
        };
        // seconds of the header, those TIDAL names, and those that are to come
        let cases = [(1, 5.0, whole), (1, 4.0, whole), (2, 5.0, whole), (2, 4.0, whole), (2, 3.0, 2.0 - f64::from(FROM) / 44_100.0), (4, 5.0, 4.0 - f64::from(FROM) / 44_100.0)];
        let mut wrong = Vec::new();
        for (header, known, expected) in cases {
            let file = padded(false, FROM, 204_800 - header * 44_100, false);
            let came = [play(&file, known, 0.0), play(&file, known, 0.5), read_known(&file, known)];
            if came.iter().any(|came| (came - expected).abs() > 1e-4) {
                wrong.push(format!("{header} s in the file, {known} s at TIDAL: up to {came:.2?} s and not {expected:.2}"));
            }
        }
        // the index knows only the first of two fragments
        let [init, first, second] = burst_in_fragments(false, Some(FROM));
        let edits = table(b"elst", &[1, in_movie_time(102_400 - FROM), FROM, 0x1_0000]);
        let at = init.windows(4).position(|bytes| bytes == b"elst").unwrap() - 4;
        let mut init = with_header(init, 102_400);
        init[at..at + edits.len()].copy_from_slice(&edits);
        for start_at in [0.0, 2.33] {
            let [init, first, second] = [&init, &first, &second].map(|part| served(part).0);
            let source = Source::Segments { init, media: vec![first, second], starts: vec![0.0, 102_400.0 / 44_100.0] };
            let came = decode_known(source, None, 5.0, start_at, 44_100, 1_000_000).map(|(_, sound)| start_at + sound.len() as f64 / 2.0 / 44_100.0);
            if !came.as_ref().is_ok_and(|came| (came - whole).abs() < 1e-4) {
                wrong.push(format!("in segments from {start_at}: up to {came:.2?} s and not {whole:.2}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_track_may_count_in_another_rate_than_the_container_names() {
        // HE-AAC that names the rate of its core, with twice that as the scale of its track
        let of_core = |mut file: Vec<u8>| {
            let at = file.windows(4).position(|bytes| bytes == b"mp4a").unwrap() + 28;
            assert_eq!(file[at..at + 4], (44_100_u32 << 16).to_be_bytes());
            file[at..at + 4].copy_from_slice(&(22_050_u32 << 16).to_be_bytes());
            file
        };
        let mut wrong = Vec::new();
        for (name, file, from, end) in [("with a list", padded(true, 5962, 434, false), 5962.0, 409_166.0), ("without one", burst(true, None), 4096.0, 409_600.0)] {
            let (file, length, place) = (of_core(file), (end - from) / 44_100.0, f64::from(2 * 101 * 1024) / 44_100.0 - from / 44_100.0);
            for start_at in [0.0, 0.03, 3.0, 6.0] {
                let (ready, sound) = decode_some(Source::File(served(&file).0), None, start_at, 44_100, 1_000_000).unwrap();
                let came = start_at + sound.len() as f64 / 2.0 / 44_100.0;
                let heard = sound.iter().step_by(2).position(|v| v.abs() > 0.2).map(|at| start_at + at as f64 / 44_100.0);
                let is_heard = if start_at < place { heard.is_some_and(|at| (at - place).abs() < 0.01) } else { heard.is_none() };
                if (ready.start - start_at).abs() > 1e-4 || (ready.duration - length).abs() > 1e-4 || (came - length).abs() > 1e-4 || !is_heard {
                    wrong.push(format!("{name} from {start_at}: told {:.2} of {:.2} s, up to {came:.2} s and not {length:.2}, the burst at {heard:.2?} and not {place:.2}", ready.start, ready.duration));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn the_rate_that_is_decoded_is_told_at_once() {
        for (name, file, rates) in [
            ("AAC-LC", burst(false, None), (44_100, 44_100)),
            ("HE-AAC", burst(true, None), (44_100, 22_050)),
            ("FLAC", flac(20), (44_100, 44_100)),
            ("WAV", wav(48_000, 0.2), (48_000, 48_000)),
        ] {
            let source = Source::File(served(&file).0);
            let ready = decode_some(source.clone(), None, 0.0, 44_100, 100).unwrap().0;
            assert_eq!((ready.rate, ready.decoded_rate), rates, "{name}");
            read_all(&source, None, 0.0, &Halt::default(), &mut |piece| {
                assert_eq!(piece.rate, ready.decoded_rate, "{name}");
                false
            })
            .unwrap();
        }
    }

    #[test]
    fn a_list_with_more_than_one_part_ends_no_song() {
        let length = in_movie_time(204_800 - 5000);
        let whole = f64::from(204_800 - 5000) / 44_100.0;
        for (more, after, expected) in [(60, 5000 + (length - 60) * 441 / 10, whole), (60, 0, whole), (60, u32::MAX, f64::from(length - 60) / 1000.0)] {
            let file = with_edits(false, &table(b"elst", &[2, length - 60, 5000, 0x1_0000, more, after, 0x1_0000]));
            let came = heard(&file, 0.0, 44_100).1;
            assert!((came - expected).abs() < 1e-4 && (read(&file) - expected).abs() < 1e-4, "{more} ms from {after}: {came} s and not {expected}");
        }
    }

    #[test]
    fn a_long_version_of_the_edit_list_ends_a_song_too() {
        let length = in_movie_time(204_800 - 1500 - 5000);
        let paused = [2, 0, 100, u32::MAX, u32::MAX, 0x1_0000, 0, length, 0, 5000, 0x1_0000];
        for words in [&[1, 0, length, 0, 5000, 0x1_0000][..], &paused] {
            let (told, came, _) = heard(&with_edits(false, &flagged(b"elst", 0x0100_0000, words)), 0.0, 44_100);
            assert!((told - f64::from(length) / 1000.0).abs() < 1e-9 && (came - told).abs() < 1e-4, "{came} s of {told}");
        }
    }

    #[test]
    fn only_a_sensible_edit_list_counts() {
        let of = |file: &[u8]| {
            let (reader, hint, _) = locate(&Source::File(served(file).0), None, 0.0, |plan| Ok(Box::new(StreamReader::start(plan)))).unwrap();
            Song::open(reader, &hint, 0.0).unwrap().lead * 44_100.0
        };
        let near = |lead: f64, expected: f64| (lead - expected).abs() < 1e-6;
        assert!(near(of(&burst(false, Some(5000))), 5000.0));
        // an empty edit (-1), a negative one, and more than a second
        for start in [u32::MAX, 0x8000_0000, 44_101, i32::MAX as u32] {
            assert!(near(of(&burst(false, Some(start))), 2048.0), "{start}");
        }
        let near_five = |edits: &[u8]| near(of(&with_edits(false, edits)), 5000.0);
        assert!(near_five(&table(b"elst", &[2, 100, u32::MAX, 0x1_0000, 4531, 5000, 0x1_0000])), "a pause before the song");
        assert!(near_five(&flagged(b"elst", 0x0100_0000, &[1, 0, 4531, 0, 5000, 0x1_0000])), "version 1");
        let paused = [2, 0, 100, u32::MAX, u32::MAX, 0x1_0000, 0, 4531, 0, 5000, 0x1_0000];
        assert!(near_five(&flagged(b"elst", 0x0100_0000, &paused)), "version 1 with a pause");
        // the second one is not there, whatever the bytes after it are
        assert!(near(of(&with_edits(false, &table(b"elst", &[1, 100, u32::MAX, 0x1_0000, 4531, 5000, 0x1_0000]))), 2048.0));
        // less than the delay of the decoder that is not there
        assert!(near(of(&burst(true, Some(100))), 0.0));
        assert!(near(of(&burst(true, None)), 4096.0));
    }

    #[test]
    fn a_broken_index_is_no_edit_list() {
        let file = burst(false, Some(5000));
        let begin = file.windows(4).position(|bytes| bytes == b"moov").unwrap() - 4;
        let index = &file[begin..begin + 600];
        let whole = Some(Edit { start: 5000, length: Some(4531) });
        assert_eq!((Edit::find(index), movie_scale(index)), (whole, Some(1000)));
        for length in 0..index.len() {
            let (edit, scale) = (Edit::find(&index[..length]), movie_scale(&index[..length]));
            assert!((edit.is_none() || edit == whole) && scale.is_none_or(|scale| scale == 1000), "{length}: {edit:?}, {scale:?}");
        }
        let long_dates = atom(b"moov", &[&flagged(b"mvhd", 0x0100_0000, &[1, 2, 3, 4, 600, 0, 9])]);
        assert_eq!(movie_scale(&long_dates), Some(600));
        for at in 0..200 {
            for byte in [0, 1, 7, 0x80, 0xff] {
                let mut broken = index.to_vec();
                broken[at] = byte;
                let _ = (Edit::find(&broken), movie_scale(&broken));
            }
        }
        let mut long = vec![0, 0, 0, 1];
        long.extend_from_slice(b"free");
        long.extend_from_slice(&u64::MAX.to_be_bytes());
        for bytes in [&long[..], &[0; 100], &[0xff; 100], &[0, 0, 0, 8, 0, 0, 0, 0].repeat(50)] {
            let noted = Arc::default();
            let mut reader = Listening { inner: Box::new(std::io::Cursor::new(bytes.to_vec())), pos: 0, from: 0, index: Arc::clone(&noted) };
            std::io::copy(&mut reader, &mut std::io::sink()).unwrap();
            assert_eq!(Edit::find(&noted.lock().unwrap()), None);
        }

        // however the bytes come, also behind a box of 8 bytes or one with a long size
        let kind = begin;
        let long_box = [&[0, 0, 0, 1][..], b"free", &20_u64.to_be_bytes(), &[0; 4]].concat();
        for between in [&[][..], &atom(b"free", &[]), &atom(b"wide", &[]).repeat(3), &long_box] {
            let file = [&file[..kind], between, &file[kind..]].concat();
            for step in [1, 7, 8, 33, 4096] {
                let noted = Arc::default();
                let mut reader = Listening { inner: Box::new(std::io::Cursor::new(file.clone())), pos: 0, from: 0, index: Arc::clone(&noted) };
                while std::io::Read::read(&mut reader, &mut vec![0; step]).unwrap() > 0 {}
                assert_eq!(Edit::find(&noted.lock().unwrap()), whole, "{} bytes between, in steps of {step}", between.len());
            }
        }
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
        let feed = Feed::start(source, None, start_at, 0.0, Tempo::SAME, Arc::new(AtomicU32::new(out_rate)), producer);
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
            read_all(&source, None, 0.0, &Halt::default(), &mut |piece| {
                samples.extend_from_slice(piece.stereo);
                rates.push(piece.rate);
                true
            })
            .unwrap();
            assert_eq!(samples.len(), 3 * 2 * 44_100, "{source:?}");
            assert!((samples[2 * 1000 + 1] * 32768.0 - 1000.0).abs() < 1.0);
            assert!(rates.iter().all(|&rate| rate == 44_100));

            let mut calls = 0;
            read_all(&source, None, 0.0, &Halt::default(), &mut |_| {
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
            let skipped = Feed::start(source.clone(), None, 0.0, 10.0, Tempo::SAME, Arc::new(AtomicU32::new(44_100)), producer);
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
        read_all(&Source::File(url), None, 0.0, &Halt::default(), &mut |piece| {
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
        let read = read_within(&fast, None, 0.0, &Halt::default(), 1_000_000, PATIENCE, &mut |piece| {
            frames += piece.stereo.len() / 2;
            true
        });
        assert!(read.is_err());
        assert!((200_000..=250_000).contains(&frames), "{frames}");

        // the bytes keep coming, so nothing else would call it stalled
        let slow = Source::File(endless(endless_wav(), vec![0; 100], Duration::from_millis(50)));
        let began = Instant::now();
        let read = read_within(&slow, None, 0.0, &Halt::default(), MOST_BYTES, Duration::from_secs(1), &mut |_| began.elapsed() < Duration::from_secs(20));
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
        read_all(&Source::File(url), Some("MP4A.40.2"), 0.0, &Halt::default(), &mut |piece| {
            lengths.push(piece.stereo.len());
            true
        })
        .unwrap();
        // the first two of silence come before the song
        assert_eq!(lengths, [[0, 0].repeat(2), [2048, 0].repeat(48)].concat());
    }

    #[test]
    fn a_stopped_reader_of_all_packets_fails() {
        let (url, _) = super::super::stream::tests::serve(Arc::new(wav(44_100, 3.0)), true);
        let halt = Halt::default();
        let mut calls = 0;
        let read = read_all(&Source::File(url), None, 0.0, &halt, &mut |_| {
            calls += 1;
            halt.stop();
            true
        });
        assert!(read.is_err());
        assert_eq!(calls, 1);

        let (silent, ..) = super::super::stream::tests::hush(None);
        let began = Instant::now();
        assert!(read_all(&Source::File(silent), None, 0.0, &halt, &mut |_| true).is_err());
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
        let feed = Feed::start(Source::File(url), None, 0.0, 0.0, Tempo::SAME, Arc::new(AtomicU32::new(44_100)), producer);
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

    #[test]
    fn at_its_own_tempo_a_song_is_handed_on_as_it_is() {
        for (codec, file) in [("FLAC", flac(20)), ("MP4A.40.2", burst(false, Some(2048)))] {
            let source = Source::File(served(&file).0);
            let mut whole = Vec::new();
            read_all(&source, Some(codec), 0.0, &Halt::default(), &mut |piece| {
                whole.extend_from_slice(piece.stereo);
                true
            })
            .unwrap();
            for out_rate in [44_100, 48_000] {
                let (mut ring, mut rest) = rtrb::RingBuffer::new(whole.len() * 2);
                let (mut out, stop) = (Output::new(44_100, out_rate).unwrap(), AtomicBool::new(false));
                out.push(&whole, &mut ring, &stop).unwrap();
                out.finish(&mut ring, &stop).unwrap();
                let expected: Vec<f32> = std::iter::from_fn(|| rest.pop().ok()).collect();
                let (_, pcm) = decode_some(source.clone(), Some(codec.into()), 0.0, out_rate, 1_000_000).unwrap();
                assert!(pcm == expected, "{codec} at {out_rate} Hz: {} and {} samples", pcm.len(), expected.len());
            }
        }
    }

    #[test]
    fn a_stretched_song_goes_back_to_its_own_samples() {
        let noise = super::super::stretch::tests::noise(100 * 4096);
        let source = Source::File(served(&flac_of(100, |frame| (noise[frame as usize] * 30_000.0) as i16)).0);
        let whole = decode_some(source.clone(), None, 0.0, 44_100, 1_000_000).unwrap().1;
        let tempo = Tempo { speed: 1.06, hold: 1.0, glide: 2.0 };
        for start_at in [0.0, 2.5] {
            let (ready, pcm) = decode_at(source.clone(), None, 0.0, start_at, tempo, 44_100, 1_000_000).unwrap();
            assert_eq!(ready.start, start_at);
            assert!((ready.duration - 100.0 * 4096.0 / 44_100.0).abs() < 1e-6, "that of the song");
            let place = ((start_at + tempo.passed(3.0)) * 44_100.0).round() as usize;
            // it may be up to 5 ms beside it, where the sound fits
            assert!((place - 230..=place + 230).any(|place| pcm[3 * 44_100 * 2..] == whole[place * 2..]), "from {start_at} s");
        }
    }

    #[test]
    fn a_stretched_song_that_breaks_off_is_heard_as_far_as_it_arrived() {
        let file = wav(44_100, 10.0);
        let source = Source::File(super::super::test_broken_server(file.len(), file[..5 * 44_100 * 4].to_vec()));
        let (producer, mut consumer) = rtrb::RingBuffer::new(20_000);
        let feed = Feed::start(source, None, 0.0, 0.0, Tempo { speed: 1.06, hold: 60.0, glide: 16.0 }, Arc::new(AtomicU32::new(44_100)), producer);
        let (began, mut samples) = (Instant::now(), 0);
        loop {
            assert!(began.elapsed() < Duration::from_secs(30) && !feed.status.finished());
            let is_over = feed.status.failed().is_some();
            match consumer.pop() {
                Ok(_) => samples += 1,
                Err(_) if is_over => break,
                Err(_) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        let heard = f64::from(samples / 2) / 44_100.0 * 1.06;
        assert!((4.9..=5.02).contains(&heard), "{heard} s of 5");
    }

    #[test]
    fn a_song_that_ends_while_it_is_stretched_is_heard_to_its_end() {
        let source = Source::File(served(&flac(60)).0);
        let tempo = Tempo { speed: 0.93, hold: 60.0, glide: 16.0 };
        for out_rate in [44_100, 48_000] {
            let (producer, mut consumer) = rtrb::RingBuffer::new(20_000);
            let feed = Feed::start(source.clone(), None, 0.0, 0.0, tempo, Arc::new(AtomicU32::new(out_rate)), producer);
            let (began, mut samples) = (Instant::now(), 0);
            loop {
                assert!(began.elapsed() < Duration::from_secs(30) && feed.status.failed().is_none());
                let is_over = feed.status.finished();
                match consumer.pop() {
                    Ok(_) => samples += 1,
                    Err(_) if is_over => break,
                    Err(_) => std::thread::sleep(Duration::from_millis(1)),
                }
            }
            let heard = f64::from(samples / 2) / f64::from(out_rate);
            let expected = 60.0 * 4096.0 / 44_100.0 / 0.93;
            assert!((heard - expected).abs() <= 0.023, "{heard} s instead of {expected} s");
            if out_rate == 44_100 {
                assert_eq!(feed.status.written(), u64::from(samples as u32 / 2));
            }
        }
    }

    #[test]
    fn a_stretching_decoder_stops_at_once() {
        let tempo = Tempo { speed: 1.08, hold: 600.0, glide: 16.0 };
        for is_heard in [true, false] {
            let url = endless(endless_wav(), vec![1; 64 * 1024], Duration::ZERO);
            let (producer, mut consumer) = rtrb::RingBuffer::new(88_200);
            let feed = Feed::start(Source::File(url), None, 0.0, 0.0, tempo, Arc::new(AtomicU32::new(48_000)), producer);
            let began = Instant::now();
            while began.elapsed() < Duration::from_millis(500) || feed.status.written() == 0 {
                assert!(began.elapsed() < Duration::from_secs(20) && feed.status.failed().is_none());
                while is_heard && consumer.pop().is_ok() {}
                std::thread::sleep(Duration::from_millis(1));
            }
            let thread = feed.thread.as_ref().unwrap();
            assert!(!thread.is_finished());
            let asked = Instant::now();
            feed.stop();
            while !thread.is_finished() {
                assert!(asked.elapsed() < Duration::from_millis(100), "is heard: {is_heard}");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}
