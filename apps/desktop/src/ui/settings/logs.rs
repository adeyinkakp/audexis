use crate::{logging, ui::theme::use_audexis_colors};
use freya::prelude::*;

#[derive(PartialEq)]
pub struct LogsPanel;

impl Component for LogsPanel {
    fn render(&self) -> impl IntoElement {
        let colors = use_audexis_colors();
        let search = use_state(String::new);
        let mut problems = use_state(|| false);
        let mut feedback = use_state(|| None::<String>);
        let mut limit = use_state(|| 50usize);
        let mut revision = use_state(|| 0u64);
        use_future(move || async move {
            let mut updates = logging::subscribe();
            revision.set(*updates.borrow_and_update());
            while updates.changed().await.is_ok() {
                revision.set(*updates.borrow_and_update());
            }
        });
        let _ = revision.read();
        let (entries, error) = logging::snapshot();
        let query = search.read().trim().to_lowercase();
        let issues_only = *problems.read();
        let filtered: Vec<_> = entries
            .into_iter()
            .filter(|entry| !issues_only || entry.level != "INFO")
            .filter(|entry| query.is_empty() || entry.text().to_lowercase().contains(&query))
            .collect();
        let count = filtered.len();
        let mut list = rect().width(Size::fill()).spacing(10.);
        if count == 0 {
            list = list.child(
                label()
                    .text("No matching log entries.")
                    .color(colors.muted_foreground),
            );
        }
        for entry in filtered.iter().take(*limit.read()) {
            let color = match entry.level.as_str() {
                "ERROR" => colors.destructive,
                "WARN" => colors.foreground,
                _ => colors.primary,
            };
            let copy = entry.clone();
            list = list.child(
                rect()
                    .width(Size::fill())
                    .padding(14.)
                    .spacing(6.)
                    .corner_radius(10.)
                    .background(colors.surface_subtle)
                    .child(
                        rect()
                            .horizontal()
                            .width(Size::fill())
                            .content(Content::Flex)
                            .cross_align(Alignment::Center)
                            .spacing(10.)
                            .child(
                                label()
                                    .text(entry.level.clone())
                                    .font_size(12.)
                                    .font_weight(FontWeight::BOLD)
                                    .color(color),
                            )
                            .child(
                                label()
                                    .text(entry.source.clone())
                                    .font_size(12.)
                                    .width(Size::flex(1.))
                                    .color(colors.muted_foreground),
                            )
                            .child(
                                label()
                                    .text(entry.time.clone())
                                    .font_size(12.)
                                    .color(colors.muted_foreground),
                            )
                            .child(Button::new().compact().flat().child("Copy").on_press(
                                move |_| {
                                    feedback.set(Some(match Clipboard::set(copy.text()) {
                                        Ok(_) => "Copied entry".into(),
                                        Err(e) => format!("Copy failed. {e:?}"),
                                    }));
                                },
                            )),
                    )
                    .child(
                        label()
                            .text(entry.message.clone())
                            .width(Size::fill())
                            .font_weight(FontWeight::BOLD),
                    )
                    .maybe_child((!entry.details.is_empty()).then(|| {
                        label()
                            .text(entry.details.clone())
                            .width(Size::fill())
                            .font_size(13.)
                    })),
            );
        }
        if count > *limit.read() {
            list = list.child(
                Button::new()
                    .outline()
                    .child("Show more")
                    .on_press(move |_| *limit.write() += 50),
            );
        }
        rect()
            .expanded()
            .content(Content::Flex)
            .spacing(14.)
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .spacing(8.)
                    .child(
                        label()
                            .text("Logs")
                            .font_size(20.)
                            .font_weight(FontWeight::BOLD)
                            .width(Size::flex(1.)),
                    )
                    .child(
                        Button::new()
                            .compact()
                            .outline()
                            .enabled(count > 0)
                            .child("Copy results")
                            .on_press(move |_| {
                                let text = filtered
                                    .iter()
                                    .map(|e| e.text())
                                    .collect::<Vec<_>>()
                                    .join("\n\n");
                                feedback.set(Some(match Clipboard::set(text) {
                                    Ok(_) => format!("Copied {count} entries"),
                                    Err(e) => format!("Copy failed. {e:?}"),
                                }));
                            }),
                    )
                    .child(
                        Button::new()
                            .compact()
                            .outline()
                            .child("Open log folder")
                            .on_press(move |_| {
                                feedback.set(logging::open_folder().err());
                            }),
                    ),
            )
            .child(
                Input::new(search)
                    .width(Size::fill())
                    .placeholder("Search by filename or message…"),
            )
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .spacing(8.)
                    .child(
                        Button::new()
                            .flat()
                            .compact()
                            .child(Checkbox::new().selected(issues_only))
                            .child("Warnings and errors only")
                            .on_press(move |_| problems.set(!issues_only)),
                    )
                    .child(rect().width(Size::flex(1.)))
                    .child(
                        label()
                            .text(format!("{count} entries"))
                            .font_size(12.)
                            .color(colors.muted_foreground),
                    ),
            )
            .maybe_child(error.map(|e| label().text(e).color(colors.destructive)))
            .maybe_child(
                feedback
                    .read()
                    .clone()
                    .map(|e| label().text(e).font_size(12.)),
            )
            .child(
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(list),
            )
    }
}
