//! Lets the audio visualizer of the Noctalia shell hear Oxytide.
//!
//! Noctalia only listens to the default output. When Oxytide plays somewhere else, this adds a
//! PipeWire link from the monitor of that output to Noctalia's listening stream. What comes out
//! of the speakers is not touched.

use std::collections::BTreeSet;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const LISTENER: &str = "noctalia-spectrum:input_";
const CHECK: Duration = Duration::from_secs(2);

/// Source port, destination port.
type Link = (String, String);

/// Keeps the links up to date; dropping it removes them.
pub struct Visualizer {
    playing: Option<Sender<bool>>,
    thread: Option<JoinHandle<()>>,
}

impl Visualizer {
    pub fn start(playing: bool) -> Option<Self> {
        let (tx, rx) = mpsc::channel::<bool>();
        let thread = std::thread::Builder::new()
            .name("oxytide-visualizer".into())
            .spawn(move || {
                let own = own_names();
                let mut playing = playing;
                let mut made = BTreeSet::new();
                loop {
                    if playing {
                        update(&own, &mut made);
                    }
                    // nothing to look for while nothing plays
                    let next = if playing {
                        rx.recv_timeout(CHECK)
                    } else {
                        rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
                    };
                    match next {
                        Ok(now) => playing = now,
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                for link in &made {
                    disconnect(link);
                }
            })
            .ok()?;
        Some(Self { playing: Some(tx), thread: Some(thread) })
    }

    pub fn set_playing(&self, playing: bool) {
        if let Some(tx) = &self.playing {
            let _ = tx.send(playing);
        }
    }
}

impl Drop for Visualizer {
    fn drop(&mut self) {
        self.playing = None;
        let until = Instant::now() + Duration::from_millis(300);
        while self.thread.as_ref().is_some_and(|t| !t.is_finished()) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// What the node name of our own playback contains (PipeWire names it after the program file).
fn own_names() -> Vec<String> {
    let mut names = vec!["oxytide".to_string()];
    if let Some(name) = std::env::current_exe().ok().and_then(|p| Some(p.file_name()?.to_str()?.to_lowercase())) {
        names.push(name);
    }
    names
}

fn update(own: &[String], made: &mut BTreeSet<Link>) {
    let Some(inputs) = pw_link(&["-i"]) else { return };
    let inputs: Vec<String> = inputs.lines().map(str::trim).filter(|l| l.starts_with(LISTENER)).map(String::from).collect();
    if inputs.is_empty() {
        // Noctalia shows no visualizer, so the links are gone as well
        made.clear();
        return;
    }
    let (Some(links), Some(outputs)) = (pw_link(&["-l"]), pw_link(&["-o"])) else { return };
    let existing = parse_links(&links);
    made.retain(|link| existing.contains(link));
    let wanted = wanted_links(own, &inputs, &outputs, &existing);
    for link in wanted.difference(&existing) {
        if pw_link(&[&link.0, &link.1]).is_some() {
            made.insert(link.clone());
        }
    }
    // Oxytide plays on another output now; an empty list only means that it is between two songs
    if !wanted.is_empty() {
        let old: Vec<Link> = made.difference(&wanted).cloned().collect();
        for link in old {
            disconnect(&link);
            made.remove(&link);
        }
    }
}

fn parse_links(text: &str) -> BTreeSet<Link> {
    let mut links = BTreeSet::new();
    let mut port = "";
    for line in text.lines() {
        let line = line.trim();
        if let Some(to) = line.strip_prefix("|-> ") {
            links.insert((port.to_string(), to.trim().to_string()));
        } else if let Some(from) = line.strip_prefix("|<- ") {
            links.insert((from.trim().to_string(), port.to_string()));
        } else {
            port = line;
        }
    }
    links
}

/// From the monitors of every output Oxytide plays on to Noctalia, channel by channel.
fn wanted_links(own: &[String], inputs: &[String], outputs: &str, existing: &BTreeSet<Link>) -> BTreeSet<Link> {
    let mut wanted = BTreeSet::new();
    for (from, to) in existing {
        let Some((node, _)) = from.rsplit_once(':') else { continue };
        let node = node.to_lowercase();
        let Some((sink, _)) = to.rsplit_once(":playback_") else { continue };
        if !own.iter().any(|name| node.contains(name.as_str())) {
            continue;
        }
        let monitor = format!("{sink}:monitor_");
        for port in outputs.lines().map(str::trim).filter(|p| p.starts_with(&monitor)) {
            let channel = &port[monitor.len()..];
            for input in inputs {
                let listens = &input[LISTENER.len()..];
                if listens == channel || listens == "MONO" || channel == "MONO" {
                    wanted.insert((port.to_string(), input.clone()));
                }
            }
        }
    }
    wanted
}

fn disconnect(link: &Link) {
    pw_link(&["-d", &link.0, &link.1]);
}

/// The output of `pw-link`, if it is there and worked.
fn pw_link(args: &[&str]) -> Option<String> {
    let out = Command::new("pw-link")
        .args(args)
        .env_remove("PIPEWIRE_NODE")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINKS: &str = "\
speaker:monitor_FL
  |-> noctalia-spectrum:input_FL
noctalia-spectrum:input_FL
  |<- speaker:monitor_FL
line2:playback_FL
  |<- alsa_playback.oxytide:output_FL
alsa_playback.oxytide:output_FL
  |-> line2:playback_FL
speaker:playback_FL
  |<- Brave:output_FL
";
    const OUTPUTS: &str = "speaker:monitor_FL\nline2:monitor_FL\nline2:monitor_FR\nline2.split:output_AUX6\n";

    fn wanted(links: &str, inputs: &[&str]) -> Vec<Link> {
        let inputs: Vec<String> = inputs.iter().map(|s| s.to_string()).collect();
        wanted_links(&["oxytide".into()], &inputs, OUTPUTS, &parse_links(links)).into_iter().collect()
    }

    fn link(a: &str, b: &str) -> Link {
        (a.into(), b.into())
    }

    #[test]
    fn links_are_read_from_both_ends_once() {
        let links = parse_links(LINKS);
        assert_eq!(links.len(), 3);
        assert!(links.contains(&link("speaker:monitor_FL", "noctalia-spectrum:input_FL")));
    }

    #[test]
    fn only_the_output_oxytide_plays_on_is_linked_channel_by_channel() {
        assert_eq!(
            wanted(LINKS, &["noctalia-spectrum:input_FL", "noctalia-spectrum:input_FR"]),
            [
                link("line2:monitor_FL", "noctalia-spectrum:input_FL"),
                link("line2:monitor_FR", "noctalia-spectrum:input_FR"),
            ]
        );
        assert_eq!(wanted(LINKS, &["noctalia-spectrum:input_MONO"]).len(), 2);
    }

    #[test]
    fn other_players_are_left_alone() {
        assert!(wanted("speaker:playback_FL\n  |<- Brave:output_FL\n", &["noctalia-spectrum:input_FL"]).is_empty());
    }

    /// Needs a running Oxytide that plays, and a stream called `noctalia-spectrum`.
    #[test]
    #[ignore]
    fn live() {
        let _v = Visualizer::start(true).unwrap();
        std::thread::sleep(Duration::from_secs(5));
    }
}
