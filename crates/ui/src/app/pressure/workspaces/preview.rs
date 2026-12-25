// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Offline theme-render fixtures. No live grant, audio device or provider credentials.
use super::*;

impl crate::App {
    /// Populate a fresh theme-render demo. Use one isolated app for each scene.
    #[doc(hidden)]
    pub fn preview_studio(&mut self, scene: &str) {
        if self.engineer.workspace.task.is_some() || self.engineer.workspace.grant.is_some() {
            return;
        }
        let Some(target) = self.studio_target() else { return };
        let view = match scene {
            "generation" => View::Generation,
            "agents-busy" | "agents-error" => View::Agents,
            "mastering" => View::Mastering,
            _ => return,
        };
        if view == View::Mastering {
            let Ok(s) = self.projects.session_mut(None) else { return };
            for id in ["eq", "utility", "multiband", "limiter"] {
                if s.execute("device.add", &json!({"track":"main","id":id})).is_err() {
                    return;
                }
            }
        }
        let e = &mut self.engineer;
        e.studio_enabled = true;
        e.status = Some(json!({"Codex":"Connected · Preview","Claude Code":"Offline · Check provider sign-in"}));
        let w = &mut e.workspace;
        w.view = view;
        w.owner = Some(target.0);
        w.current = Some(target);
        w.preview_peak = Some(0.58);
        match view {
            View::Generation => {
                e.suno.query = "Night train".into();
                e.suno.receive_songs(&json!({"ok":true,"songs":[
                    {"id":"one","title":"Night Train to the Coast · extended instrumental with live strings and a half-time breakdown · final studio version"},
                    {"id":"two","title":"Night Train · percussion variation"},
                    {"id":"three","title":"Night Train · alternate vocal"}
                ]}));
                let name = self.projects.active().and_then(|id| self.projects.name(id)).unwrap_or("Untitled");
                e.studio.set_destination(Some(target), name);
                e.studio.preview_stems();
                e.studio.preview_create();
                self.settings.browser_open = true;
                self.browser.place = Some(crate::browser::Place::Studio("takes"));
                self.detail_open = true;
            }
            View::Agents => {
                e.provider = usize::from(scene == "agents-error");
                w.goal = "Lower Bass by 0.5 dB and verify the new level. Leave all other tracks unchanged.".into();
                w.preview_task(target, scene == "agents-busy");
            }
            View::Mastering => w.selected = 2,
            View::Arrangement => {}
        }
    }
}

impl Engineer {
    pub(in crate::app) fn preview_title(&mut self, ctx: &Context) -> Option<&'static str> {
        let peak = self.workspace.preview_peak.as_mut()?;
        *peak = 0.55 + 0.27 * ctx.input(|i| (i.time * 4.0).sin() as f32);
        Some(
            "Night Train to the Coast · extended instrumental edition with strings · arrangement revision 24 · mastering comparison",
        )
    }
}
