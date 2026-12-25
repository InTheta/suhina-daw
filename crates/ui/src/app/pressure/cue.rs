// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Studio borrows the browser's independent sample voice, including asynchronous decode.
use super::{Context, Page};
use crate::{App, browser::browser_view};

impl App {
    pub(in crate::app) fn stop_studio_cue(&mut self) {
        self.engineer.studio.cue = None;
        self.engineer.studio.cueing = None;
        self.engineer.studio.cue_seconds = 0.;
        self.engineer.studio.seek_from = 0.;
        if self.engineer.cue_owner.take().is_some() {
            browser_view::stop_preview(&mut self.browser, &mut self.projects);
            self.browser.forget_unselected();
        }
    }

    pub(in crate::app) fn poll_studio_cue(&mut self, ctx: &Context) {
        if self.engineer.studio.cue.is_none() && self.engineer.cue_owner.is_none() {
            return;
        }
        let visible = self.studio_browser_visible()
            || self.engineer.workspace.generation()
            || (super::visible(ctx) && self.engineer.studio.page == Page::Stems);
        let Some(target) = self.studio_target().filter(|_| visible) else {
            self.stop_studio_cue();
            return;
        };
        let request = self.engineer.studio.cue.take();
        let source = self.session().and_then(|s| s.source());
        if self.engineer.cue_owner.as_ref().is_some_and(|(owner, file)| *owner != target || file.as_deref() != source) {
            self.stop_studio_cue();
            return;
        }
        if let Some(request) = request {
            let file = source.map(std::path::Path::to_owned);
            let offset = std::mem::take(&mut self.engineer.studio.seek_from);
            if request.is_none() || request != self.engineer.studio.cueing {
                self.stop_studio_cue();
            }
            let Some(path) = request else { return };
            if let Err(why) = browser_view::can_preview(&self.projects) {
                self.engineer.studio.notice = why;
                return;
            }
            self.engineer.studio.notice.clear();
            self.engineer.cue_owner = Some((target, file));
            self.engineer.studio.cueing = Some(path.clone());
            self.engineer.studio.cue_seconds = offset;
            browser_view::preview_sample(&mut self.browser, &mut self.projects, path, offset);
        }
        let Some(path) = &self.engineer.studio.cueing else { return };
        if !self.browser.preview_active_for(&path.to_string_lossy()) {
            // Another browser action or transport start took ownership.
            self.engineer.studio.cueing = None;
            self.engineer.cue_owner = None;
            return;
        }
        self.browser.poll();
        if let Err(error) =
            browser_view::poll_preview(ctx, &mut self.browser, &mut self.projects, self.settings.preview_volume)
        {
            self.engineer.studio.notice = error;
            self.stop_studio_cue();
        } else if !self.browser.preview_active_for(&path.to_string_lossy()) {
            self.stop_studio_cue();
        } else if let Some(monitor) = self.session().and_then(|s| s.player()).map(|p| p.preview_monitor())
            && monitor.playing()
        {
            self.engineer.studio.cue_seconds = monitor.seconds();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::OpenAs;
    use suhina_engine::{AudioPool, Renderer};
    use suhina_session::{Player, Session, blank_project};
    use suhina_test_support::{WavFormat, write_wav};

    #[test]
    fn cue_uses_the_sample_voice_and_pending_audio_cannot_follow_a_tab_switch() {
        let mut app = App::new();
        let ctx = Context::default();
        app.engineer.studio_enabled = true;
        app.settings.browser_open = true;
        app.browser.place = Some(crate::browser::Place::Studio("takes"));
        let project = blank_project();
        let mut renderer = Renderer::stopped(&project, &AudioPool::new(), 48000, suhina_session::devices()).unwrap();
        let mut session = Session::new(project);
        session.attach_player(Player::new(renderer.controller(), None));
        app.set_session(session, &[]);
        let path = std::env::temp_dir().join(format!("studio-cue-{}.wav", std::process::id()));
        write_wav(&path, 48000, 1, WavFormat::Int16, &vec![0.1; 48000]);
        app.engineer.studio.cue = Some(Some(path.clone()));
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_secs(5) {
            app.poll_studio_cue(&ctx);
            if !app.browser.preview_pending() {
                break;
            }
            std::thread::yield_now();
        }
        let mut block = [0.0; 2048];
        renderer.process(&mut block);
        let player = app.session().unwrap().player().unwrap();
        assert!(player.preview_monitor().playing(), "{}", app.engineer.studio.notice);
        assert!(!player.monitor().running());
        assert!(block.iter().any(|s| s.abs() > 0.001));
        assert!(!app.session().unwrap().has_unsaved_changes());
        app.engineer.studio.cue = Some(None);
        app.poll_studio_cue(&ctx);
        renderer.process(&mut block);
        assert!(!app.session().unwrap().player().unwrap().preview_monitor().playing());
        app.engineer.studio.cue = Some(Some(path.clone()));
        app.poll_studio_cue(&ctx);
        app.open_project(Session::new(blank_project()), &[], OpenAs::NewTab).unwrap();
        app.poll_studio_cue(&ctx);
        assert!(app.engineer.studio.cueing.is_none());
        assert!(!app.browser.preview_pending());
        assert!(app.browser.previewing.is_none());
        let _ = std::fs::remove_file(path);
    }
}
