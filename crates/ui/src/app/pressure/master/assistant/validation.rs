// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Run the same deterministic meter checks in the editor and over MCP.
use super::super::measure::reference;
use super::*;
use std::sync::mpsc::TryRecvError;

#[derive(Default)]
pub(super) struct Validation {
    worker: Option<Receiver<Result<Value, String>>>,
    rows: Vec<Value>,
    error: Option<String>,
}

impl Validation {
    fn poll(&mut self) {
        while let Some(rx) = &self.worker {
            match rx.try_recv() {
                Ok(Ok(row)) => self.rows.push(row),
                Ok(Err(e)) => {
                    self.error = Some(e);
                    self.worker = None;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    if self.rows.len() != reference::count() {
                        self.error = Some("Meter check interrupted".into());
                    }
                }
            }
        }
    }
    fn status(&self) -> &'static str {
        if self.worker.is_some() {
            "running"
        } else if self.error.is_some() || self.rows.iter().any(|v| v["passed"] != true) {
            "failed"
        } else if self.rows.is_empty() {
            "idle"
        } else {
            "passed"
        }
    }
    pub(super) fn request(&mut self, start: bool, blocked: bool) -> Result<Value, String> {
        self.poll();
        if start {
            if self.worker.is_some() {
                return Err("A meter check is already running".into());
            }
            if blocked {
                return Err("Stop playback and recording before checking the meter".into());
            }
            let (tx, rx) = channel();
            std::thread::Builder::new()
                .name("meter-check".into())
                .spawn(move || {
                    for row in reference::checks() {
                        if tx.send(row).is_err() {
                            break;
                        }
                    }
                })
                .map_err(|_| "Cannot start the meter check")?;
            *self = Self { worker: Some(rx), ..Self::default() };
        }
        Ok(
            json!({"state":self.status(),"pending":self.worker.is_some(),"completed":self.rows.len(),"total":reference::count(),
            "reference":"FFmpeg 8.1.1 ebur128 (frozen)","fixtures":self.rows,"error":self.error}),
        )
    }
    pub(super) fn show(&mut self, ui: &mut Ui, blocked: bool) {
        self.poll();
        ui.collapsing("Meter validation",|ui|{
            ui.small("Compare 12 test signals with saved FFmpeg readings. No playback or project audio.");
            if self.worker.is_some(){
                ui.ctx().request_repaint_after(Duration::from_millis(250));
                ui.spinner();
                ui.small(format!("{} / {} complete",self.rows.len(),reference::count()));
            }else if button_if(ui,"Check meters",!blocked).on_disabled_hover_text("Stop playback and recording first").clicked(){
                if let Err(e)=self.request(true,blocked){self.error=Some(e);}
                ui.ctx().request_repaint();
            }
            if let Some(e)=&self.error{ui.label(e);}
            if self.rows.is_empty(){return;}
            let passes=self.rows.iter().filter(|r|r["passed"]==true).count();
            ui.strong(format!("{passes} / {} passed · {}",reference::count(),self.status()));
            ui.small("Differences in LUFS, range (LU) and peak (dBTP)");
            for row in &self.rows{
                let delta=|key:&str|row[key]["delta"].as_f64().map_or_else(||"—".into(),|v|format!("{v:+.3}"));
                ui.small(format!("{}{}   {}   {}   {}", if row["passed"]==true{""}else{"Failed · "},row["fixture"].as_str().unwrap_or_default(),
                    delta("integrated_lufs"),delta("lra_lu"),delta("true_peak_dbtp")));
            }
            ui.small("Limits ±0.1 LUFS, ±0.5 LU and ±0.2 dBTP. Full-band noise uses ±0.5 dBTP because interpolation filters differ.");
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn busy_and_interrupted_checks_cannot_pass() {
        let mut v = Validation::default();
        assert!(v.request(true, true).is_err());
        let (tx, rx) = channel();
        v.worker = Some(rx);
        assert!(v.request(true, false).is_err());
        tx.send(Ok(json!({"passed":true}))).unwrap();
        drop(tx);
        let result = v.request(false, false).unwrap();
        assert_eq!(result["completed"], 1);
        assert_eq!(result["state"], "failed");
    }
}
