// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use suhina_session::{InputChoice, audio::DeviceInfo};

fn unique<'a, T>(mut matches: impl Iterator<Item = &'a T>) -> Option<&'a T> {
    let item = matches.next()?;
    matches.next().is_none().then_some(item)
}

fn device<'a>(host: &'a HostInfo, name: &str) -> Option<&'a DeviceInfo> {
    unique(host.devices.iter().filter(|d| d.name.trim().eq_ignore_ascii_case(name)))
        .filter(|d| d.name == name && profiles::label(name))
}

fn formats(host: &HostInfo, d: &DeviceInfo, exclusive: bool) -> (Vec<u32>, Vec<u32>) {
    let rates = RATES.into_iter().filter(|r| d.sample_rates.contains(r) || d.default_sample_rate == Some(*r)).collect();
    let blocks = BLOCKS
        .into_iter()
        .filter(|b| d.buffer_sizes.contains(b) || (host.name == "WASAPI" && !exclusive && *b == 480))
        .collect();
    (rates, blocks)
}

fn same_input(host: &HostInfo, choice: &InputChoice, output: &OutputInfo) -> bool {
    let Some(name) = output.input.as_deref() else { return *choice == InputChoice::Off && output.input_channels == 0 };
    let Some(input) = unique(host.inputs.iter().filter(|i| i.name.trim().eq_ignore_ascii_case(name))) else {
        return false;
    };
    input.name == name
        && output.input_channels > 0
        && match choice {
            InputChoice::Off => false,
            InputChoice::Default => input.default && host.inputs.iter().filter(|i| i.default).count() == 1,
            InputChoice::Named(n) => n == name && profiles::label(n) && InputChoice::from_text(n) == *choice,
        }
}

impl App {
    pub(super) fn current_host(&self, output: &OutputInfo) -> Result<HostInfo, String> {
        let choice = self.projects.output_choice();
        let hosts = self.projects.audio_system().ok_or("No audio system")?.hosts();
        let bad = "Current audio route unavailable or ambiguous";
        let host = unique(hosts.iter().filter(|h| h.name.trim().eq_ignore_ascii_case(&output.host)))
            .filter(|h| {
                h.error.is_none()
                    && h.name == output.host
                    && profiles::label(&h.name)
                    && choice
                        .host
                        .as_ref()
                        .map_or_else(|| h.default && hosts.iter().filter(|h| h.default).count() == 1, |n| *n == h.name)
            })
            .ok_or(bad)?;
        let current = device(host, &output.device).ok_or(bad)?;
        if !choice.device.as_ref().map_or_else(
            || current.default && host.devices.iter().filter(|d| d.default).count() == 1,
            |n| *n == current.name,
        ) || output.exclusive != (host.name == "ASIO" || (host.name == "WASAPI" && choice.exclusive))
            || (host.name == "WASAPI" && choice.exclusive && !current.exclusive)
            || !same_input(host, &choice.input, output)
            || output.cue_pair != choice.cue_pair
        {
            return Err(bad.into());
        }
        Ok(host.clone())
    }

    fn eligible(&self, output: &OutputInfo, host: &HostInfo, d: &DeviceInfo) -> bool {
        if device(host, &d.name).is_none() {
            return false;
        }
        if d.name == output.device {
            return true;
        }
        let choice = self.projects.output_choice();
        // Changing an output key can silently recall a mic and default track input.
        // Never activate it or overwrite a remembered input on the other endpoint.
        let next = OutputChoice { device: Some(d.name.clone()), ..choice.clone() };
        choice.input == InputChoice::Off
            && output.input.is_none()
            && output.input_channels == 0
            && self.projects.remembered_input(&next).is_none_or(|i| i == InputChoice::Off)
            && next.device_key() != choice.device_key()
            && d.channels == output.channels
            && (host.name != "WASAPI" || !output.exclusive || d.exclusive)
    }

    pub(super) fn check_device(&self, profile: Profile, output: &OutputInfo, name: &str) -> Result<DeviceInfo, String> {
        let host = self.current_host(output)?;
        let d = device(&host, name).ok_or("Output unavailable or ambiguous")?;
        let (rates, blocks) = formats(&host, d, output.exclusive);
        if !self.eligible(output, &host, d) || !rates.contains(&profile.rate) || !blocks.contains(&profile.frames) {
            return Err("Choose a supported format and a compatible output with inputs off".into());
        }
        Ok(d.clone())
    }

    pub(super) fn latency_profiles(&mut self, target: Target) -> Result<Value, String> {
        let output = self
            .session()
            .and_then(Session::player)
            .and_then(|p| p.output_info())
            .filter(|o| !o.failed && !o.fallback)
            .ok_or("Open a working output first")?;
        let host = self.current_host(&output)?;
        let devices = host
            .devices
            .iter()
            .filter(|d| self.eligible(&output, &host, d))
            .map(|d| {
                let (rates, blocks) = formats(&host, d, output.exclusive);
                json!({"device":d.name,"channels":d.channels,"sampleRates":rates,"bufferFrames":blocks})
            })
            .collect::<Vec<_>>();
        let profiles = self
            .profiles()?
            .into_iter()
            .map(|saved| {
                let mut row = saved.value();
                row["available"] = json!(
                    saved.host == host.name
                        && devices.iter().any(|d| d["device"] == saved.device
                            && d["sampleRates"].as_array().is_some_and(|a| a.contains(&row["sampleRate"]))
                            && d["bufferFrames"].as_array().is_some_and(|a| a.contains(&row["bufferFrames"])))
                );
                row
            })
            .collect::<Vec<_>>();
        Ok(json!({"project":target.0,"host":output.host,"device":output.device,"sampleRate":output.sample_rate,
            "bufferFrames":output.engine_block,"devices":devices,"profiles":profiles}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_endpoint_is_not_selectable() {
        let host = HostInfo {
            devices: ["USB", " usb "]
                .into_iter()
                .map(|name| DeviceInfo { name: name.into(), ..DeviceInfo::default() })
                .collect(),
            ..HostInfo::default()
        };
        assert!(device(&host, "USB").is_none());
        assert!(device(&host, " usb ").is_none());
    }
}
