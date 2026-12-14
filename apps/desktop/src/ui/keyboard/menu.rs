use super::*;

#[derive(PartialEq)]
pub(crate) struct KeyboardMenu {
    pub child: Element,
}
impl Component for KeyboardMenu {
    fn render(&self) -> impl IntoElement {
        let MenuGroup { group_id } = use_consume::<MenuGroup>();
        let window = Platform::get().current_window();
        let focused_node = window.focused_accessibility_node;
        let previous = use_hook(|| *window.focused_accessibility_id.peek());
        use_side_effect(move || group_id.request_focus());
        use_future(move || async move {
            let ticker = RenderingTicker::get();
            ticker.tick().await;
            if group_id.is_focused() {
                Platform::get()
                    .current_window()
                    .send(UserEvent::FocusAccessibilityNode(
                        AccessibilityFocusStrategy::Forward(
                            AccessibilityFocusMovement::InsideGroup,
                        ),
                    ));
            }
        });
        use_drop(move || {
            let role = focused_node.peek().role();
            if matches!(role, AccessibilityRole::Menu | AccessibilityRole::MenuItem) {
                previous.request_focus();
            }
        });
        rect()
            .content(Content::fit())
            .on_key_down(move |event: Event<KeyboardEventData>| {
                let strategy = match event.key {
                    Key::Named(NamedKey::ArrowDown) => {
                        AccessibilityFocusStrategy::Forward(AccessibilityFocusMovement::InsideGroup)
                    }
                    Key::Named(NamedKey::ArrowUp) => AccessibilityFocusStrategy::Backward(
                        AccessibilityFocusMovement::InsideGroup,
                    ),
                    _ => return,
                };
                event.stop_propagation();
                event.prevent_default();
                Platform::get()
                    .current_window()
                    .send(UserEvent::FocusAccessibilityNode(strategy));
            })
            .child(self.child.clone())
    }
}
