// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Independent, project-scoped monitoring of two finished renders.
use super::*;
use crate::App;
use crate::kit::controls::{button, button_if, choice_word};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
pub(super) mod assistant;
mod measure;
mod panel;
mod player;
use player::Player;

type Audio = Vec<[f32; 2]>;
struct Analysis {
    rate: u32,
    sources: Vec<Value>,
    trace: Vec<Vec<Option<f64>>>,
    pair: Option<[Arc<Audio>; 2]>,
    delay: i64,
    gain: [f64; 2],
    seconds: f64,
}

impl Analysis {
    fn short_term(&self, index: usize, seconds: f64) -> Option<f64> {
        self.pair.as_ref()?;
        let window = ((seconds * f64::from(self.rate)) as usize).checked_div(self.rate as usize / 10)?;
        *self.trace.get(index)?.get(window.checked_sub(1)?)?
    }
}

fn decode(path: &Path) -> Result<(Audio, u32), String> {
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav"))
        || !path.metadata().is_ok_and(|m| m.is_file() && m.len() <= 400_000_000)
    {
        return Err("Choose a local WAV up to 400 MB".into());
    }
    let data = suhina_media::decode_file(path).map_err(|_| "Cannot decode WAV")?;
    if data.samples.is_empty() || !matches!(data.channels, 1 | 2) || !data.samples.iter().all(|s| s.is_finite()) {
        return Err("Choose a nonempty mono or stereo WAV with finite samples".into());
    }
    let frames = data.samples.chunks_exact(usize::from(data.channels)).map(|f| [f[0], f[f.len() - 1]]).collect();
    Ok((frames, data.sample_rate))
}

fn levels(path: &Path, a: &Audio, rate: u32, trace: &mut Vec<Option<f64>>) -> Result<Value, String> {
    let mut v = measure::scan(a, rate, trace)?;
    v["name"] = json!(path.file_name().unwrap_or_default().to_string_lossy());
    v["seconds"] = json!(a.len() as f64 / f64::from(rate));
    Ok(v)
}

fn matching(sources: &[Value]) -> Result<[f64; 2], String> {
    let mut loudness = [0.; 2];
    let mut target = -14.0_f64;
    for (n, v) in sources.iter().enumerate() {
        let i = v["integrated_lufs"].as_f64().ok_or("Cannot match silent or very short audio")?;
        let tp = v["true_peak_dbtp"].as_f64().ok_or("No peak measurement")?;
        loudness[n] = i;
        target = target.min(i).min(i - tp - 1.);
    }
    Ok(loudness.map(|i| target - i))
}

fn analyze(paths: Vec<PathBuf>) -> Result<Analysis, String> {
    let (mut a, rate) = decode(&paths[0])?;
    let mut trace = vec![Vec::new(), Vec::new()];
    if paths.len() == 1 {
        return Ok(Analysis {
            rate,
            sources: vec![levels(&paths[0], &a, rate, &mut trace[0])?],
            trace,
            pair: None,
            delay: 0,
            gain: [0.; 2],
            seconds: a.len() as f64 / f64::from(rate),
        });
    }
    let (mut b, other) = decode(&paths[1])?;
    if rate != other {
        return Err("Use two WAVs with the same sample rate".into());
    }
    let delay = measure::align(&a, &b, rate)?;
    if delay > 0 {
        b.drain(..delay as usize);
    } else {
        a.drain(..delay.unsigned_abs() as usize);
    }
    let length = a.len().min(b.len());
    a.truncate(length);
    b.truncate(length);
    let sources = vec![levels(&paths[0], &a, rate, &mut trace[0])?, levels(&paths[1], &b, rate, &mut trace[1])?];
    let gain = matching(&sources)?;
    Ok(Analysis {
        rate,
        sources,
        trace,
        pair: Some([Arc::new(a), Arc::new(b)]),
        delay,
        gain,
        seconds: length as f64 / f64::from(rate),
    })
}

#[derive(Default)]
pub(in crate::app) struct Master {
    pending: Option<Receiver<Result<Analysis, String>>>,
    analysis: Option<Analysis>,
    player: Option<Player>,
    error: Option<String>,
    side_b: bool,
    blind: bool,
    flip: bool,
    raw: bool,
    trim: [f64; 2],
    position: f64,
    picker: Option<bool>,
}

impl Master {
    fn start(&mut self, paths: Vec<PathBuf>) -> Result<(), String> {
        if !(1..=2).contains(&paths.len()) || self.pending.is_some() {
            return Err("Choose one WAV to measure or two for A/B".into());
        }
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("master-analysis".into())
            .spawn(move || {
                let _ = tx.send(analyze(paths));
            })
            .map_err(|_| "Cannot start measurement")?;
        *self = Self { pending: Some(rx), ..Self::default() };
        Ok(())
    }

    fn poll(&mut self) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Ok(v)) => self.analysis = Some(v),
                Ok(Err(e)) => self.error = Some(e),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.error = Some("Measurement interrupted".into()),
                Err(_) => return,
            }
            self.pending = None;
        }
        if self.player.as_ref().is_some_and(Player::failed) {
            self.stop();
            self.error = Some("Monitor disconnected. Check the default audio output.".into());
        }
    }

    fn stop(&mut self) {
        if let Some(p) = self.player.take() {
            self.position = p.position();
        }
    }
    pub(super) fn monitor_open(&self) -> bool {
        self.player.is_some()
    }

    fn playing(&self) -> bool {
        self.player.as_ref().is_some_and(Player::playing)
    }
    pub(super) fn cursor(&self) -> f64 {
        self.player.as_ref().map_or(self.position, Player::position)
    }

    fn gains(&self, a: &Analysis) -> [f64; 2] {
        let mut gains = if self.raw { [0.; 2] } else { a.gain };
        let mut pad = 0_f64;
        for (i, g) in gains.iter_mut().enumerate() {
            *g += self.trim[i];
            pad = pad.max(a.sources[i]["true_peak_dbtp"].as_f64().unwrap_or_default() + *g + 0.1);
        }
        gains.map(|g| g - pad)
    }

    fn control(&mut self, p: &Value, blocked: bool) -> Result<(), String> {
        if p["reset"] == true {
            *self = Self::default();
            return Ok(());
        }
        let data = self.analysis.as_ref().ok_or("Load two renders first")?;
        let [a, b] = data.pair.as_ref().ok_or("Choose two WAVs for A/B")?;
        let play = p["playing"].as_bool().unwrap_or_else(|| self.playing());
        if play && blocked {
            return Err("Stop arrangement playback and recording before auditioning".into());
        }
        let mut seek = p["seconds"].as_f64();
        if seek.is_some_and(|s| !(0.0..=data.seconds).contains(&s)) {
            return Err("Seek outside comparison range".into());
        }
        let blind = p["blind"].as_bool().unwrap_or(self.blind);
        if blind != self.blind {
            let mut byte = [0];
            if blind {
                getrandom::fill(&mut byte).map_err(|_| "Cannot randomize")?;
            }
            let actual = self.side_b ^ self.flip;
            self.flip = blind && byte[0] & 1 == 1;
            self.blind = blind;
            self.side_b = if blind { false } else { actual };
        }
        if let Some(side) = p["side"].as_str() {
            self.side_b = side == "B";
        }
        for (i, key) in ["trim_a_db", "trim_b_db"].iter().enumerate() {
            if let Some(t) = p[key].as_f64() {
                self.trim[i ^ usize::from(self.flip)] = t.clamp(-12., 12.);
            }
        }
        if let Some(m) = p["matched"].as_bool() {
            self.raw = !m;
        }
        if play && seek.unwrap_or_else(|| self.cursor()) >= data.seconds {
            seek = Some(0.);
        }
        if play && self.player.is_none() {
            self.player = Some(Player::new(a.clone(), b.clone(), data.rate)?);
            seek = Some(seek.unwrap_or(self.position));
        }
        if let Some(t) = seek {
            self.position = t;
        }
        let [ga, gb] = self.gains(data).map(|db| 10_f32.powf(db as f32 / 20.));
        if let Some(player) = &mut self.player {
            player.control(self.side_b ^ self.flip, play, seek, ga, gb);
        }
        self.error = None;
        Ok(())
    }

    fn state(&self) -> Value {
        let seconds = self.cursor();
        let mut v = json!({"pending":self.pending.is_some(),"error":self.error,"playing":self.playing(),
            "seconds":seconds,"side":if self.side_b{"B"}else{"A"},"blind":self.blind,"matched":!self.raw,
            "output":"System default","ready":self.analysis.is_some()});
        if let Some(a) = &self.analysis {
            v["sample_rate"] = json!(a.rate);
            v["duration_seconds"] = json!(a.seconds);
            v["pair"] = json!(a.pair.is_some());
            if !self.blind {
                v["sources"] = json!(a.sources);
                if a.pair.is_some() {
                    for index in 0..a.trace.len() {
                        v["sources"][index]["short_term_lufs"] = json!(a.short_term(index, seconds));
                    }
                    v["b_delay_frames"] = json!(a.delay);
                    v["gain_db"] = json!(self.gains(a));
                    v["trim_db"] = json!(self.trim);
                }
            }
        }
        v
    }

    pub(super) fn request(&mut self, id: &str, p: &Value, blocked: bool) -> Result<Value, String> {
        self.poll();
        let path = |key: &str| p[key].as_str().map(PathBuf::from).ok_or("Missing WAV path");
        match id {
            "studio.masterMeasure" => self.start(vec![path("path")?])?,
            "studio.masterLoad" => self.start(vec![path("a")?, path("b")?])?,
            "studio.masterControl" => self.control(p, blocked)?,
            "studio.masterState" => {}
            _ => return Err("Unknown mastering operation".into()),
        }
        Ok(self.state())
    }
}

pub(super) fn blocked(s: &Session) -> bool {
    s.is_recording() || s.records_arrangement() || s.player().is_some_and(|p| p.monitor().running())
}

pub(super) fn latency(s: &Session) -> Value {
    let Some((pre, main)) = s.mastering_latency() else { return Value::Null };
    let rate = s.player().map_or(0, |p| p.sample_rate());
    let total = pre.saturating_add(main);
    json!({"pre_main_frames":pre,"main_frames":main,"total_frames":total,"sample_rate":rate,
        "ms":(rate>0).then(||1000.*f64::from(total)/f64::from(rate))})
}

impl App {
    pub fn take_master_picker(&mut self) -> Option<bool> {
        self.engineer.master.picker.take()
    }
    pub fn set_master_files(&mut self, files: Vec<PathBuf>) {
        let master = &mut self.engineer.master;
        if let Err(error) = master.start(files) {
            master.error = Some(error);
        }
    }

    pub(in crate::app) fn monitor_master(&mut self) {
        if self.engineer.master.player.is_some()
            && (!self.engineer.mastering_open()
                || self.studio_target() != self.engineer.studio.destination
                || self.session().is_none_or(blocked))
        {
            self.engineer.master.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matching_respects_the_quieter_side_and_true_peak() {
        let pair = [
            json!({"integrated_lufs":-10.0,"true_peak_dbtp":-1.0}),
            json!({"integrated_lufs":-17.0,"true_peak_dbtp":0.5}),
        ];
        assert_eq!(matching(&pair).unwrap(), [-8.5, -1.5]);
        assert!(matching(&[Value::Null, Value::Null]).is_err());
    }
    #[test]
    fn monitoring_state_cannot_reveal_blind_sources_or_change_project_audio() {
        let frames = Arc::new(vec![[0., 0.]; 48000]);
        let a = Analysis {
            rate: 48000,
            delay: 42,
            gain: [-3., -2.],
            seconds: 1.,
            sources: vec![json!({"name":"first","true_peak_dbtp":-1.}), json!({"name":"second","true_peak_dbtp":-2.})],
            trace: vec![vec![Some(-22.)], vec![Some(-21.)]],
            pair: Some([frames.clone(), frames]),
        };
        assert_eq!(a.short_term(0, 0.), None);
        assert_eq!(a.short_term(1, 0.1), Some(-21.));
        assert_eq!(a.short_term(0, 0.2), None);
        let mut deck = Master { analysis: Some(a), ..Default::default() };
        assert!(deck.control(&json!({"playing":true}), true).is_err());
        assert!(deck.control(&json!({"seconds":2.}), false).is_err());
        deck.control(&json!({"seconds":0.1,"trim_a_db":1.}), false).unwrap();
        let state = deck.state();
        assert_eq!(state["sources"][0]["short_term_lufs"], -22.);
        assert_eq!(state["gain_db"], json!([-2., -2.]));
        deck.control(&json!({"blind":true,"side":"B"}), false).unwrap();
        let blind = deck.state();
        assert!(blind.get("sources").is_none() && blind.get("gain_db").is_none());
        let actual = deck.side_b ^ deck.flip;
        deck.control(&json!({"blind":false}), false).unwrap();
        assert_eq!(deck.side_b, actual);
        assert_eq!(deck.cursor(), 0.1);
        deck.control(&json!({"reset":true}), false).unwrap();
        assert_eq!(deck.state()["ready"], false);
    }
}
