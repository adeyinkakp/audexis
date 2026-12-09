use super::*;
use crate::services::media_tools::Tool;

#[derive(PartialEq)]
pub(super) struct MediaToolsPanel;

impl Component for MediaToolsPanel {
    fn render(&self) -> impl IntoElement {
        rect()
            .width(Size::fill())
            .spacing(20.)
            .child(
                label()
                    .text("Media tools")
                    .font_size(22.)
                    .font_weight(FontWeight::BOLD),
            )
            .child(ToolRow { tool: Tool::YtDlp })
            .child(ToolRow { tool: Tool::Ffmpeg })
    }
}

#[derive(PartialEq)]
struct ToolRow {
    tool: Tool,
}

impl Component for ToolRow {
    fn render(&self) -> impl IntoElement {
        let services = use_consume::<Arc<AppServices>>();
        let runtime = use_consume::<Handle>();
        let tool = self.tool;
        let mut path = use_state(|| None::<String>);
        let mut busy = use_state(|| true);
        let mut error = use_state(|| None::<String>);
        let initial = services.clone();
        let rt = runtime.clone();
        use_future(move || {
            let initial = initial.clone();
            let rt = rt.clone();
            async move {
                match rt.spawn(async move { initial.tool_path(tool).await }).await {
                    Ok(Ok(value)) => path.set(value),
                    Ok(Err(e)) => error.set(Some(e.to_string())),
                    Err(e) => error.set(Some(e.to_string())),
                }
                busy.set(false);
            }
        });
        let current = path.read().clone();
        let install = current.is_none();
        let working = *busy.read();
        rect()
            .width(Size::fill())
            .spacing(6.)
            .child(label().text(tool.name()).font_weight(FontWeight::BOLD))
            .child(label().text(current.unwrap_or_else(|| {
                if working {
                    "Please wait…"
                } else {
                    "Not installed"
                }
                .into()
            })))
            .child(
                Button::new()
                    .enabled(!working)
                    .child(if install { "Install" } else { "Uninstall" })
                    .on_press(move |_| {
                        if *busy.peek() {
                            return;
                        }
                        busy.set(true);
                        error.set(None);
                        let svc = services.clone();
                        let job = runtime
                            .spawn(async move { svc.set_tool_installed(tool, install).await });
                        spawn(async move {
                            match job.await {
                                Ok(Ok(value)) => path.set(value),
                                Ok(Err(e)) => error.set(Some(e.to_string())),
                                Err(e) => error.set(Some(e.to_string())),
                            }
                            busy.set(false);
                        });
                    }),
            )
            .maybe_child(error.read().clone().map(|message| label().text(message)))
    }
}
