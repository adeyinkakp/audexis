use freya::prelude::*;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const FOLLOW_DURATION: Duration = Duration::from_millis(650);

#[derive(Clone, Copy)]
pub(super) struct LyricsScroll {
    pub controller: ScrollController,
    last_follow: State<i32>,
    task: State<Option<TaskHandle>>,
}

impl LyricsScroll {
    pub fn stop(&mut self) {
        if let Some(task) = self.task.take() {
            task.cancel();
        }
    }

    pub fn follow_to(&mut self, target: i32, reduce_motion: bool) {
        self.stop();
        let target = target.min(0);
        self.controller.stop();
        let from = self.controller.position().y as i32;
        if from == target {
            return;
        }
        if reduce_motion {
            self.controller.scroll_to_y(target);
            self.last_follow.set(self.controller.position().y as i32);
            return;
        }
        let mut controller = self.controller;
        let mut last_follow = self.last_follow;
        let mut task = self.task;
        let ticker = RenderingTicker::get();
        let platform = Platform::get().current_window();
        task.set(Some(spawn(async move {
            let started = Instant::now();
            platform.request_redraw();
            loop {
                ticker.tick().await;
                let progress = started.elapsed().as_secs_f64() / FOLLOW_DURATION.as_secs_f64();
                let y = interpolate(from, target, progress);
                if controller.scroll_to_y(y) {
                    last_follow.set(controller.position().y as i32);
                }
                if progress >= 1.0 {
                    break;
                }
                platform.request_redraw();
            }
            task.set(None);
        })));
    }
}

fn interpolate(from: i32, to: i32, progress: f64) -> i32 {
    let t = progress.clamp(0.0, 1.0);
    let eased = t * t * (3.0 - 2.0 * t);
    (from as f64 + (to as f64 - from as f64) * eased).round() as i32
}

pub(super) fn use_lyrics_scroll_controller(
    mut on_manual_scroll: impl FnMut() + 'static,
) -> LyricsScroll {
    let controller = use_scroll_controller(ScrollConfig::default);
    let mut task = use_state(|| None::<TaskHandle>);
    let mut last_follow = use_state(|| 0);
    use_side_effect(move || {
        let y = controller.position().y as i32;
        if y != *last_follow.peek() {
            last_follow.set(y);
            if let Some(running) = task.take() {
                running.cancel();
            }
            on_manual_scroll();
        }
    });
    LyricsScroll {
        controller,
        last_follow,
        task,
    }
}

pub(super) fn follow_target(
    active: Option<usize>,
    count: usize,
    heights: &HashMap<usize, f32>,
    viewport: f32,
) -> Option<i32> {
    let active = active.filter(|index| *index < count)?;
    if !viewport.is_finite() || viewport <= 0.0 {
        return None;
    }
    let mut top = viewport * 0.32;
    let mut active_top = top;
    for index in 0..count {
        let height = *heights.get(&index)?;
        if !height.is_finite() || height < 0.0 {
            return None;
        }
        if index == active {
            active_top = top;
        }
        top += height;
    }
    let max_scroll = (top + viewport * 0.65 - viewport).max(0.0);
    Some(-((active_top - viewport / 3.0).clamp(0.0, max_scroll).round() as i32))
}
