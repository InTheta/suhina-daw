// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A cached song can be referenced by ID. Never infer an ID from the title or upload a clip.
use crate::{
    App,
    kit::{menu, widgets::Action},
};
use egui::{Context, Id, Ui};
use serde_json::json;
use std::path::Path;

fn cache_id<'a>(file: &'a Path, root: &Path) -> Option<&'a str> {
    let folder = file.parent()?;
    if folder.parent()? != root {
        return None;
    }
    let s = folder.file_name()?.to_str()?;
    (s.len() == 36
        && s.bytes()
            .enumerate()
            .all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() }))
    .then_some(s)
}

impl App {
    pub(in crate::app) fn enable_suno_clip_actions(&self, ctx: &Context) {
        ctx.data_mut(|d| d.insert_temp(Id::unique("studio-clip-source"), self.studio_enabled()));
    }
    pub(crate) fn suno_clip_actions(ui: &mut Ui, file: &str, title: &str, actions: &mut Vec<Action>) {
        if !ui.ctx().data(|d| d.get_temp::<bool>(Id::unique("studio-clip-source")).unwrap_or(false)) {
            return;
        }
        let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) else { return };
        let root = Path::new(&home).join("Music/Pressure/Suno");
        let Some(id) = cache_id(Path::new(file.strip_prefix(r"\\?\").unwrap_or(file)), &root) else { return };
        for (label, action) in [
            ("Create from Suno source", "create"),
            ("Extend in Suno", "extend"),
            ("Cover in Suno", "cover"),
            ("Mash up in Suno…", "mashup"),
            ("Create Suno video…", "video"),
            ("Split Suno stems", "split"),
        ] {
            if menu::entry(ui, label, None, true).clicked() {
                actions.push(Action::new("studio.browser.action", json!({"id":id,"action":action,"title":title})));
                ui.close();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_reference_a_song_inside_the_cache() {
        let root = Path::new("cache/Suno");
        let id = "00000000-0000-4000-8000-000000000000";
        assert_eq!(cache_id(&root.join(id).join("voice.wav"), root), Some(id));
        assert_eq!(cache_id(&root.join("unknown/song.wav"), root), None);
        assert_eq!(cache_id(&Path::new("elsewhere").join(id).join("voice.wav"), root), None);
    }
}
