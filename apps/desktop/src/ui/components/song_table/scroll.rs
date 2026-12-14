use freya::prelude::*;

#[derive(Clone, Copy)]
pub struct TableScroll {
    pub controller: ScrollController,
    pub viewport: State<(f32, f32)>,
    shift: State<bool>,
}

impl TableScroll {
    pub fn wheel(&self, event: &Event<WheelEventData>) {
        let (x, y) = if *self.shift.peek() && event.source.is_device() {
            (event.delta_y, event.delta_x)
        } else {
            (event.delta_x, event.delta_y)
        };
        if !x.is_finite() || !y.is_finite() || (x == 0.0 && y == 0.0) {
            return;
        }
        event.stop_propagation();
        let mut controller = self.controller;
        controller.stop();
        let current = controller.position();
        if x.abs() > y.abs() {
            controller.scroll_to_x((current.x + x as f32).round() as i32);
        } else {
            controller.scroll_to_y((current.y + y as f32).round() as i32);
        }
    }

    pub fn key(&mut self, event: &Event<KeyboardEventData>, down: bool) {
        if event.key == Key::Named(NamedKey::Shift) {
            self.shift.set(down);
        }
    }
}

pub fn use_table_scroll() -> TableScroll {
    TableScroll {
        controller: use_scroll_controller(ScrollConfig::default),
        viewport: use_state(|| (0., 0.)),
        shift: use_state(|| false),
    }
}
