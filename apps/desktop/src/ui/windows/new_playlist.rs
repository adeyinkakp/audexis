use crate::services::AppServices;
use crate::ui::components::PlaylistForm;
use freya::prelude::*;
use std::sync::Arc;

pub(crate) struct NewPlaylist {
    pub(crate) services: Arc<AppServices>,
    pub(crate) runtime: tokio::runtime::Handle,
}
impl App for NewPlaylist {
    fn render(&self) -> impl IntoElement {
        let services = self.services.clone();
        let runtime = self.runtime.clone();
        use_provide_context(move || services);
        use_provide_context(move || runtime);
        crate::ui::theme::use_app_theme(self.services.clone());
        let name = use_state(String::new);
        let window_id = Platform::window_id();
        rect()
            .expanded()
            .content(Content::Flex)
            .theme_background()
            .theme_color()
            .padding(24.)
            .spacing(16.)
            .child(
                label()
                    .text("New playlist")
                    .font_size(20.)
                    .font_weight(FontWeight::BOLD),
            )
            .child(
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(PlaylistForm {
                        playlist_id: None,
                        name,
                        on_saved: EventHandler::new(move |_| {
                            Platform::get().close_window(window_id);
                        }),
                        on_cancel: Some(EventHandler::new(move |_| {
                            Platform::get().close_window(window_id);
                        })),
                    }),
            )
    }
}
