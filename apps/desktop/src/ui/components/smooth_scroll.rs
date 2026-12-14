use crate::services::AppServices;
use freya::prelude::*;
use std::sync::Arc;

#[derive(PartialEq)]
pub struct SmoothScroll {
    children: Vec<Element>,
    horizontal: bool,
    spacing: f32,
}
impl SmoothScroll {
    pub fn new() -> Self {
        Self {
            children: Vec::new(),
            horizontal: false,
            spacing: 0.0,
        }
    }
    pub fn horizontal(mut self) -> Self {
        self.horizontal = true;
        self
    }
    pub fn spacing(mut self, spacing: f32) -> Self {
        self.spacing = spacing;
        self
    }
}
impl ChildrenExt for SmoothScroll {
    fn children_mut(&mut self) -> &mut Vec<Element> {
        &mut self.children
    }
}
impl Component for SmoothScroll {
    fn render(&self) -> impl IntoElement {
        let services = use_consume::<Arc<AppServices>>();
        let reduce_motion = services
            .user_config
            .lock()
            .map(|c| c.reduce_motion)
            .unwrap_or(true);
        let horizontal = self.horizontal;
        let mut controller = use_scroll_controller(ScrollConfig::default);
        let mut shift = use_state(|| false);
        let direction = if self.horizontal {
            Direction::Horizontal
        } else {
            Direction::Vertical
        };
        super::VisibilityViewport::new().child(
            rect()
                .expanded()
                .on_global_key_down(move |event: Event<KeyboardEventData>| {
                    if event.key == Key::Named(NamedKey::Shift) {
                        shift.set(true);
                    }
                })
                .on_global_key_up(move |event: Event<KeyboardEventData>| {
                    if event.key == Key::Named(NamedKey::Shift) {
                        shift.set(false);
                    }
                })
                .child(
                    ScrollView::new_controlled(controller)
                        .direction(direction)
                        .child(
                            rect()
                                .direction(direction)
                                .width(if self.horizontal {
                                    Size::Inner
                                } else {
                                    Size::fill()
                                })
                                .spacing(self.spacing)
                                .on_wheel(move |event: Event<WheelEventData>| {
                                    let (x, y) = if *shift.peek() && event.source.is_device() {
                                        (event.delta_y, event.delta_x)
                                    } else {
                                        (event.delta_x, event.delta_y)
                                    };
                                    if !x.is_finite()
                                        || !y.is_finite()
                                        || (x.abs() > y.abs()) != horizontal
                                    {
                                        return;
                                    }
                                    let delta = if horizontal { x } else { y };
                                    if delta == 0. {
                                        return;
                                    }
                                    event.stop_propagation();
                                    let line = event.source == WheelSource::Line;
                                    if line && !reduce_motion {
                                        controller.animate_from(
                                            controller.animated_position(controller.position()),
                                        );
                                    } else {
                                        controller.stop();
                                    }
                                    let delta = if line { delta * 20. / 53. } else { delta };
                                    let current = controller.position();
                                    if horizontal {
                                        controller
                                            .scroll_to_x((current.x + delta as f32).round() as i32);
                                    } else {
                                        controller
                                            .scroll_to_y((current.y + delta as f32).round() as i32);
                                    }
                                })
                                .children(self.children.clone()),
                        ),
                ),
        )
    }
}
