//! Build and present one frame for every visible surface.

use wayland_client::QueueHandle;

use crate::app::surface::{sid, Kind};
use crate::config;
use crate::app::{overlay_wanted, toasts_wanted, AppState, Change};
use crate::ui::render::fb::{Buf, Rect};
use crate::ui::scene::{damage, CpuRenderer, Item};

struct Job {
    idx: usize,
    kind: Kind,
    items: Vec<Item>,
    hits: Vec<crate::app::surface::Hit>,
    input: Vec<[i32; 4]>,
    changed: Option<Rect>,
    /// The dashboard's section column, when it has to be scrolled.
    scroll: Option<crate::panels::dashboard::DashScroll>,
}

impl AppState {
    /// Take the services' state into the model and repaint if it differs. The
    /// only way in: a copy made elsewhere would leave nothing to repaint for.
    pub(super) fn sync_services(&mut self) {
        // The unchanged check locks and compares without cloning (this runs on
        // every loop tick while an animation drains).
        if !self.services.matches(
            &self.model.net,
            &self.model.bt,
            &self.model.audio,
            &self.model.brightness,
        ) {
            // Asked before the state is copied: a write stops being pending
            // only once the state holds its value.
            let vol_drag = self
                .services
                .pending_volume
                .lock()
                .map(|p| p.is_some())
                .unwrap_or(false)
                || self.input.dragging_volume;
            let mic_drag = self
                .services
                .pending_mic
                .lock()
                .map(|p| p.is_some())
                .unwrap_or(false)
                || self.input.dragging_mic;
            let snap = self.services.snapshot();
            let local_vol = self.model.audio.volume;
            let local_mic = self.model.audio.mic_volume;
            self.model.net = snap.net;
            self.model.bt = snap.bt;
            self.model.audio = snap.audio;
            self.model.brightness = snap.brightness;
            // Don't let a stale snapshot yank the slider back while a
            // debounced write is still in flight.
            if vol_drag {
                self.model.audio.volume = local_vol;
            }
            if mic_drag {
                self.model.audio.mic_volume = local_mic;
            }
            self.dirty_all();
        }
    }

    pub fn render(&mut self, qh: &QueueHandle<Self>) {
        self.sync_services();
        self.sync_comp();
        self.sync_ws_pills();
        self.apply_zones();
        self.sync_launcher();
        self.sync_icons();

        let Some(shm) = self.shm.clone() else { return };
        let Some(comp) = self.comp.clone() else {
            return;
        };
        let fonts = &self.fonts;

        let mut jobs: Vec<Job> = Vec::new();
        let mut map: Vec<(usize, Kind)> = Vec::new();
        let mut unmap: Vec<(usize, Kind)> = Vec::new();

        for i in 0..self.outs.len() {
            // A slot whose output unplugged keeps its index but has no
            // surfaces until the output returns.
            if !self.outs[i].connected {
                continue;
            }
            // ---------------------------------------------------- bar --
            {
                let surf = &self.outs[i].bar;
                // Configure already requests a full frame. A hidden bar can
                // legitimately present an empty scene; a buffer release alone
                // must not submit it again or bypass the frame callback.
                if surf.conf_px.is_none() {
                    map.push((i, Kind::Bar));
                } else if surf.ready() {
                    let scene = crate::bar::build(self, i);
                    let changed = if surf.prev_items.is_empty() {
                        None
                    } else {
                        damage(&surf.prev_items, &scene.items, fonts)
                    };
                    if changed.is_some()
                        || surf.change == Change::Full
                        || surf.prev_items.is_empty()
                    {
                        // The bar's shape may have changed, and the sidebar's
                        // backdrop is cut around it.
                        if self.model.panel == Some(crate::model::Panel::Dashboard) {
                            self.outs[i].overlay.change = Change::Full;
                        }
                        jobs.push(Job {
                            idx: i,
                            kind: Kind::Bar,
                            items: scene.items,
                            hits: scene.hits,
                            input: scene.input,
                            changed,
                            scroll: None,
                        });
                    }
                }
            }

            // ------------------------------------------------ overlay --
            {
                let overlay = &self.outs[i].overlay;
                if self.overlay_held(i) {
                    // The frozen copy is still being taken: nothing of the
                    // overview may reach the compositor before it is answered.
                } else if overlay_wanted(self, i) {
                    if overlay.conf_px.is_none() {
                        map.push((i, Kind::Overlay));
                    } else if overlay.ready() || overlay.prev_items.is_empty() {
                        if let Some(scene) = crate::panels::build(self, i) {
                            let prev_empty = self.outs[i].overlay.prev_items.is_empty();
                            // Diff like the bar: a hover or a moving card only
                            // repaints the region that changed, and an identical
                            // frame is not presented at all.
                            let changed = if prev_empty {
                                None
                            } else {
                                damage(&self.outs[i].overlay.prev_items, &scene.items, fonts)
                            };
                            // The carousel's spring tail can move sub-pixel for
                            // several refreshes while the rounded card boxes,
                            // fades and pans stay identical. Still commit a
                            // no-op frame on the compositor's clock: skipping
                            // identical frames would drop its frame callback,
                            // and the eventual 1 px snap would land with no
                            // frame in between (a visible cadence hole).
                            let spring_active = self.model.panel
                                == Some(crate::model::Panel::Wallpaper)
                                && self.wall_scroll.is_active();
                            // The sidebar's backdrop leaves the bar clickable,
                            // so its icons can switch faces instead of just
                            // dismissing; empty stretches of the strip dismiss.
                            let (sw, sh) = (
                                self.outs[i].screen_w as i32,
                                self.outs[i].screen_h as i32,
                            );
                            let input = if self.model.panel == Some(crate::model::Panel::Dashboard)
                            {
                                crate::bar::around_bar(
                                    &crate::bar::build(self, i).solid,
                                    sw,
                                    sh,
                                    crate::settings::edge() == config::Edge::Top,
                                )
                            } else {
                                vec![[0, 0, sw, sh]]
                            };
                            let reshaped = self.outs[i].overlay.input.as_ref() != Some(&input);
                            if prev_empty || changed.is_some() || spring_active || reshaped {
                                let changed = if changed.is_none() && !prev_empty {
                                    Some(Rect::new(0, 0, 0, 0))
                                } else {
                                    changed
                                };
                                jobs.push(Job {
                                    idx: i,
                                    kind: Kind::Overlay,
                                    items: scene.items,
                                    hits: scene.hits,
                                    input,
                                    changed,
                                    scroll: None,
                                });
                            } else {
                                self.outs[i].overlay.change = Change::Nothing;
                            }
                        }
                    }
                } else if overlay.buffers.is_some() || overlay.conf_px.is_some() {
                    unmap.push((i, Kind::Overlay));
                }
            }

            // ---------------------------------------------- dashboard --
            {
                let surf = &self.outs[i].dashboard;
                if crate::app::dashboard_wanted(self, i) {
                    if surf.conf_px.is_none() {
                        map.push((i, Kind::Dashboard));
                    } else if surf.ready() || surf.prev_items.is_empty() {
                        if let Some(scene) = crate::panels::dashboard::build(self, i) {
                            jobs.push(Job {
                                idx: i,
                                kind: Kind::Dashboard,
                                items: scene.items,
                                hits: scene.hits,
                                input: scene.input,
                                changed: None,
                                scroll: scene.scroll,
                            });
                        }
                    }
                } else if surf.buffers.is_some() || surf.conf_px.is_some() {
                    unmap.push((i, Kind::Dashboard));
                }
            }

            // ----------------------------------------------- identify --
            {
                let surf = &self.outs[i].identify;
                if self.identify_active() {
                    if surf.conf_px.is_none() {
                        map.push((i, Kind::Identify));
                    } else if surf.ready() || surf.prev_items.is_empty() {
                        let items = identify_items(self, i);
                        jobs.push(Job {
                            idx: i,
                            kind: Kind::Identify,
                            items,
                            hits: Vec::new(),
                            input: vec![[
                                0,
                                0,
                                self.outs[i].screen_w as i32,
                                self.outs[i].screen_h as i32,
                            ]],
                            changed: None,
                            scroll: None,
                        });
                    }
                } else if surf.buffers.is_some() || surf.conf_px.is_some() {
                    unmap.push((i, Kind::Identify));
                }
            }

            // ------------------------------------------------- toasts --
            {
                let surf = &self.outs[i].toasts;
                if toasts_wanted(self, i) {
                    if surf.conf_px.is_none() {
                        map.push((i, Kind::Toasts));
                    } else if surf.ready() || surf.prev_items.is_empty() {
                        if let Some(scene) = crate::panels::toasts::build(self, i) {
                            jobs.push(Job {
                                idx: i,
                                kind: Kind::Toasts,
                                items: scene.items,
                                hits: scene.hits,
                                input: scene.input,
                                changed: None,
                                scroll: None,
                            });
                        }
                    }
                } else if surf.buffers.is_some() || surf.conf_px.is_some() {
                    unmap.push((i, Kind::Toasts));
                }
            }
        }

        for (i, kind) in map {
            let out = &mut self.outs[i];
            let surf = out.surf_mut(kind);
            if kind == Kind::Bar && surf.surface.is_some() {
                // The bar's initial commit already asked for a Configure.
                if surf.conf_px.is_none() {
                    surf.request_map();
                }
            } else {
                surf.request_map();
            }
        }
        for (i, kind) in unmap {
            self.outs[i].surf_mut(kind).unmap();
        }

        if let Some(mut w) = self.settings_win.take() {
            w.render(self, &shm, &comp, qh);
            self.settings_win = Some(w);
        }

        let mut rehover = false;
        let picker_up = self.model.panel == Some(crate::model::Panel::Wallpaper);
        for job in jobs {
            let dash_off = &mut self.dash_off;
            let committed = {
                let out = &mut self.outs[job.idx];
                let surf = out.surf_mut(job.kind);
                let picker = job.kind == Kind::Overlay && picker_up;
                // Once the picker's background has fully arrived it writes
                // the whole surface itself.
                surf.opaque = picker
                    && matches!(job.items.first(), Some(Item::Backdrop { replace: true, .. }));
                surf.present(
                    &shm,
                    &comp,
                    qh,
                    sid(job.idx, job.kind),
                    job.input,
                    job.changed,
                    |buf, clip| {
                        let mut clipped = buf.clipped(clip);
                        let Some(sc) = job.scroll else {
                            if picker {
                                CpuRenderer::new(fonts).render_banded(&job.items, &mut clipped);
                            } else {
                                CpuRenderer::new(fonts).render(&job.items, &mut clipped);
                            }
                            return;
                        };
                        // The section column scrolls: items[1..fixed_end] live
                        // in content coordinates and the scene has no viewport
                        // clip, so render them offscreen and blit the band.
                        CpuRenderer::new(fonts).render(&job.items[..1], &mut clipped);
                        let s = clipped.s;
                        let pw = (sc.viewport.w as f32 * s).round() as u32;
                        let ph = (sc.content_h as f32 * s).round() as u32;
                        if pw > 0 && ph > 0 {
                            let need = pw as usize * ph as usize;
                            if dash_off.len() < need {
                                dash_off.resize(need, 0);
                            }
                            dash_off[..need].fill(0);
                            {
                                let mut ob =
                                    Buf::new(&mut dash_off[..need], pw, ph, pw).with_scale(s);
                                CpuRenderer::new(fonts)
                                    .render(&job.items[1..sc.fixed_end], &mut ob);
                            }
                            let src = Buf::new(&mut dash_off[..need], pw, ph, pw);
                            let band = Rect::new(
                                0,
                                (sc.scroll as f32 * s).round() as u32,
                                (sc.viewport.w as f32 * s).round() as u32,
                                (sc.viewport.h as f32 * s).round() as u32,
                            );
                            let dy = (sc.viewport.y as f32 * s).round() as i32;
                            clipped.blit_over((sc.x as f32 * s).round() as i32, dy, &src, band);
                        }
                        CpuRenderer::new(fonts).render(&job.items[sc.fixed_end..], &mut clipped);
                    },
                )
            };
            if committed {
                let out = &mut self.outs[job.idx];
                match job.kind {
                    Kind::Bar => out.bar_hits = job.hits,
                    Kind::Overlay => out.overlay_hits = job.hits,
                    Kind::Toasts => out.toast_hits = job.hits,
                    Kind::Dashboard => out.dashboard_hits = job.hits,
                    Kind::Identify | Kind::Wall => {}
                }
                out.surf_mut(job.kind).prev_items = job.items;
                // A wheel scroll, a view switch or a growing card moves
                // things under a still pointer: the hover (and the × it
                // shows) must follow the new layout. It never selects.
                if self.input.follows((job.idx, job.kind), self.model.panel) {
                    rehover = true;
                }
            }
        }

        if rehover {
            self.update_hover();
        }
        self.render_wallpapers(&shm, &comp, qh);
    }
}

fn identify_items(app: &AppState, i: usize) -> Vec<Item> {
    use crate::ui::scene::{Align, Column, Frame, TextNode};
    let out = &app.outs[i];
    let (sw, sh) = (out.screen_w, out.screen_h);
    let (w, h) = (280, 180);
    let x = sw.saturating_sub(w) / 2;
    let y = sh.saturating_sub(h) / 2;
    let s = crate::config::scheme();
    let card = Frame::new(
        Column::new()
            .gap(2)
            .align(Align::Center)
            .child(
                TextNode::new((i + 1).to_string())
                    .size(crate::config::FONT_HERO)
                    .family(crate::ui::render::font::Family::Mono)
                    .color(s.teal)
                    .width(240)
                    .halign(crate::ui::scene::HAlign::Center),
            )
            .child(
                TextNode::new(out.name.clone())
                    .size(crate::config::FONT_TITLE)
                    .family(crate::ui::render::font::Family::Sans)
                    .color(s.fg)
                    .width(240)
                    .halign(crate::ui::scene::HAlign::Center),
            )
            .child(
                TextNode::new(format!("{}×{}", sw, sh))
                    .size(crate::config::FONT_MICRO)
                    .family(crate::ui::render::font::Family::Mono)
                    .color(s.muted)
                    .width(240)
                    .halign(crate::ui::scene::HAlign::Center),
            )
            .child(
                TextNode::new("Click to dismiss")
                    .size(crate::config::FONT_MICRO)
                    .family(crate::ui::render::font::Family::Sans)
                    .color(s.muted)
                    .width(240)
                    .halign(crate::ui::scene::HAlign::Center),
            ),
    )
    .size(w, h)
    .pad(16)
    .radius(20.0)
    .bg(crate::config::alpha(s.bg, 0.94))
    .border(2.0, s.teal)
    .into();
    crate::ui::scene::layout(&card, Rect::new(x, y, w, h), &app.fonts)
}
