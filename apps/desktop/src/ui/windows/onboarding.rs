use super::title_bar;
use crate::{services::AppServices, ui::theme};
use freya::prelude::*;
use std::sync::Arc;
use tokio::runtime::Handle;

fn dismiss(services: &AppServices) {
    if let Err(error) = services.update_config(|config| config.needs_onboarding = false) {
        tracing::warn!(%error, "Could not save onboarding preference");
    }
}

pub fn use_onboarding(services: Arc<AppServices>, runtime: Handle) {
    use_hook(move || {
        if !services
            .user_config
            .lock()
            .is_ok_and(|c| c.needs_onboarding)
        {
            return;
        }
        spawn(async move {
            let pool = services.db.pool.clone();
            let roots = runtime
                .spawn(async move { audexis_core::file_watcher::get_library_roots(&pool).await })
                .await;
            if matches!(roots, Ok(Ok(ref folders)) if !folders.is_empty()) {
                dismiss(&services);
                return;
            }
            let on_close = services.clone();
            let window = title_bar::configure(WindowConfig::new_app(Welcome { services, runtime }))
                .with_title("Welcome to Audexis")
                .with_decorations(cfg!(target_os = "macos"))
                .with_size(480., 440.)
                .with_min_size(460., 420.)
                .with_on_close(move |_, _| {
                    dismiss(&on_close);
                    CloseDecision::Close
                });
            let _ = Platform::get().launch_window(window).await;
        });
    });
}

struct Welcome {
    services: Arc<AppServices>,
    runtime: Handle,
}

impl App for Welcome {
    fn render(&self) -> impl IntoElement {
        theme::use_app_theme(self.services.clone());
        let colors = theme::use_audexis_colors();
        let mut busy = use_state(|| false);
        let mut error = use_state(|| None::<String>);
        let window = Platform::window_id();
        let skip = self.services.clone();
        let services = self.services.clone();
        let runtime = self.runtime.clone();
        let close = move || {
            dismiss(&skip);
            Platform::get().close_window(window);
        };
        let bar = if cfg!(target_os = "macos") {
            title_bar::TitleBar {
                child: label().text("").into_element(),
            }
            .into_element()
        } else {
            rect()
                .horizontal()
                .width(Size::fill())
                .height(Size::px(48.))
                .content(Content::Flex)
                .cross_align(Alignment::Center)
                .child(
                    rect()
                        .width(Size::flex(1.))
                        .height(Size::fill())
                        .window_drag(),
                )
                .children(title_bar::window_controls(colors.foreground, close.clone()))
                .into_element()
        };
        let body = rect()
            .width(Size::fill())
            .height(Size::flex(1.))
            .main_align(Alignment::Center)
            .cross_align(Alignment::Center)
            .padding(26.)
            .spacing(16.)
            .child(
                ImageViewer::new(Bytes::from_static(include_bytes!(
                    "../../../../../icons/audexis-iOS-Default-256@1x.png"
                )))
                .width(Size::px(72.))
                .height(Size::px(72.)),
            )
            .child(label().text("Welcome to Audexis").font_size(28.).font_weight(FontWeight::BOLD))
            .child(
                label()
                    .width(Size::px(370.))
                    .text("Choose a music folder to start your library. Audexis will scan it for songs and watch for changes.")
                    .text_align(TextAlign::Center)
                    .color(colors.muted_foreground),
            )
            .maybe_child(error.read().clone().map(|message| {
                label().text(message).text_align(TextAlign::Center).max_lines(2).font_size(13.)
            }))
            .child(
                rect().horizontal().spacing(12.).cross_align(Alignment::Center)
                    .child(Button::new().flat().enabled(!*busy.read()).child("Skip for now")
                        .on_press(move |_| close()))
                    .child(Button::new().filled().enabled(!*busy.read())
                        .child(if *busy.read() { "Adding folder…" } else { "Choose music folder" })
                        .on_press(move |_| {
                            let services = services.clone();
                            let runtime = runtime.clone();
                            busy.set(true);
                            error.set(None);
                            spawn(async move {
                                match crate::ui::import_music_folder(&services, &runtime).await {
                                    Ok(true) => {
                                        dismiss(&services);
                                        Platform::get().close_window(window);
                                    }
                                    Ok(false) => busy.set(false),
                                    Err(reason) => {
                                        tracing::warn!(%reason, "Could not import music folder");
                                        error.set(Some(format!("Could not add folder. {reason}")));
                                        busy.set(false);
                                    }
                                }
                            });
                        }))
            )
            .child(label().text("Manage folders anytime in Settings → Library.").font_size(13.).color(colors.muted_foreground));
        rect()
            .expanded()
            .theme_background()
            .theme_color()
            .content(Content::Flex)
            .child(bar)
            .child(body)
    }
}
