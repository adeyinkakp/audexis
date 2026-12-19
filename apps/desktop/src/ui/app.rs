use crate::{
    services::AppServices,
    ui::{routes::Route, theme::use_app_theme},
};
use freya::{prelude::*, router::*};
use std::sync::Arc;
use tokio::runtime::Handle;
pub struct AudexisApp {
    pub services: Arc<AppServices>,
    pub runtime: Handle,
}

impl App for AudexisApp {
    fn render(&self) -> impl IntoElement {
        let services = self.services.clone();
        let runtime = self.runtime.clone();

        use_provide_context(move || services);
        use_provide_context(move || runtime);

        use_app_theme(self.services.clone());
        super::windows::onboarding::use_onboarding(self.services.clone(), self.runtime.clone());
        super::windows::updates::use_update_checks(self.services.clone(), self.runtime.clone());
        super::hooks::use_app_state(self.services.clone(), self.runtime.clone());
        let mut notification = use_state(|| None::<String>);
        let notices = self.services.plugins.notices.clone();
        let timer = self.runtime.clone();
        use_future(move || {
            let mut messages = notices.subscribe();
            let timer = timer.clone();
            async move {
                loop {
                    match messages.recv().await {
                        Ok(message) => notification.set(Some(message)),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                    let delay = {
                        let _guard = timer.enter();
                        tokio::time::sleep(std::time::Duration::from_secs(4))
                    };
                    delay.await;
                    notification.set(None);
                }
            }
        });
        let colors = super::theme::use_audexis_colors();
        let expanded = *super::hooks::use_playback().expanded.read();

        rect()
            .expanded()
            .theme_background()
            .theme_color()
            .content(Content::Flex)
            .maybe_child(
                (!expanded
                    && cfg!(target_os = "macos")
                    && !crate::ui::windows::title_bar::windows_title_bar())
                .then_some(crate::ui::windows::title_bar::TitleBar {
                    child: label().text("").into_element(),
                }),
            )
            .maybe_child(
                (!cfg!(any(target_os = "macos", target_os = "windows")))
                    .then(ContextMenuViewer::new),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .child(Router::<Route>::new(|| {
                        RouterConfig::default().with_initial_path(Route::Home)
                    })),
            )
            .maybe_child(notification.read().clone().map(|message| {
                rect()
                    .position(Position::new_absolute().bottom(94.).right(24.))
                    .layer(Layer::Overlay)
                    .interactive(false)
                    .width(Size::px(320.))
                    .padding(14.)
                    .corner_radius(12.)
                    .background(colors.popover)
                    .border(Border::new().width(1.).fill(colors.border))
                    .child(label().text(message).max_lines(4).color(colors.foreground))
            }))
    }
}
