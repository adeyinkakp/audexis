use super::{media::PlaylistOccurrence, sortable_motion::use_drag_offset};
use crate::ui::{hooks::use_playback, theme::use_audexis_colors};
use freya::prelude::*;
use std::sync::Arc;

#[derive(Clone, Copy)]
struct DropTarget<T: 'static>(State<Option<(T, T)>>);

pub(super) fn provide_track_drag<T: Clone + 'static>() {
    use_provide_context(|| DropTarget::<T>(State::create(None)));
}

#[derive(Clone, PartialEq)]
pub(super) struct QueueEntryDrag {
    pub queue_id: String,
}

#[derive(PartialEq)]
pub(super) struct TrackDragRow<T: Clone + PartialEq + 'static> {
    pub item: T,
    pub title: String,
    pub artist: String,
    pub file_id: i64,
    pub path: String,
    pub child: Element,
    pub on_move: EventHandler<(T, T)>,
}

impl Component for TrackDragRow<QueueEntryDrag> {
    fn render(&self) -> impl IntoElement {
        let playback = use_playback();
        self.render_row(68., |item| {
            playback
                .queue
                .read()
                .queue_ids
                .iter()
                .position(|q| q == &item.queue_id)
                .map(|i| i as i64)
        })
    }
}

impl Component for TrackDragRow<PlaylistOccurrence> {
    fn render(&self) -> impl IntoElement {
        self.render_row(64., |item| {
            (item.playlist == self.item.playlist).then_some(item.ord)
        })
    }
}

impl<T: Clone + PartialEq + 'static> TrackDragRow<T> {
    fn render_row(&self, height: f32, position: impl Fn(&T) -> Option<i64>) -> Element {
        let colors = use_audexis_colors();
        let mut drag = use_drag::<T>();
        let DropTarget(mut drop_target) = use_consume::<DropTarget<T>>();
        let services = use_consume::<Arc<crate::services::AppServices>>();
        let reduced = services
            .user_config
            .lock()
            .map(|c| c.reduce_motion)
            .unwrap_or(true);
        let source = drag.read().clone().filter(|item| position(item).is_some());
        use_side_effect_with_deps(&source, move |source| {
            if source.is_none() {
                drop_target.set_if_modified(None);
            }
        });
        let is_source = source.as_ref() == Some(&self.item);
        let destination = drop_target
            .read()
            .as_ref()
            .filter(|(owner, _)| Some(owner) == source.as_ref())
            .map(|(_, target)| target.clone());
        let is_target = destination.as_ref() == Some(&self.item) && !is_source;
        let target = self.item.clone();
        let hover_target = target.clone();
        let cleanup_id = self.item.clone();
        use_drop(move || {
            if drag.peek().as_ref() == Some(&cleanup_id) {
                drag.set(None);
                drop_target.set(None);
            }
        });
        let from = source.as_ref().and_then(&position);
        let to = destination.as_ref().and_then(&position);
        let index = position(&self.item);
        let shift = match (from, to, index) {
            (Some(from), Some(to), Some(index)) if from < to && index > from && index <= to => {
                -height
            }
            (Some(from), Some(to), Some(index)) if from > to && index >= to && index < from => {
                height
            }
            _ => 0.0,
        };
        let offset = use_drag_offset(shift, reduced, source.is_some());

        let content = rect()
            .width(Size::fill())
            .height(Size::px(height))
            .background(if is_target {
                colors.primary_washed
            } else {
                Color::TRANSPARENT
            })
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(height))
                    .offset_y(offset)
                    .interactive(source.is_none())
                    .opacity(if is_source { 0.0 } else { 1.0 })
                    .child(self.child.clone()),
            );
        let preview = rect()
            .width(Size::px(260.0))
            .padding(8.0)
            .horizontal()
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(10.0)
            .corner_radius(8.0)
            .background(colors.popover)
            .border(Border::new().width(1.0).fill(colors.primary))
            .child(super::Artwork {
                file_id: self.file_id,
                path: self.path.clone(),
                size: 40.0,
            })
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(3.0)
                    .child(
                        label()
                            .text(crate::ui::display_text(self.title.clone()))
                            .width(Size::fill())
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .font_size(12.0)
                            .color(colors.foreground),
                    )
                    .child(
                        label()
                            .text(crate::ui::display_text(self.artist.clone()))
                            .width(Size::fill())
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .font_size(10.0)
                            .color(colors.muted_foreground),
                    ),
            );
        let on_move = self.on_move.clone();
        DropZone::new(move |source: T| {
            drop_target.set(None);
            if source != target {
                on_move.call((source, target.clone()));
            }
        })
        .child(
            DragZone::new(self.item.clone())
                .child(content)
                .drag_threshold(6.0)
                .drag_element(preview),
        )
        .on_drag_over(move |hovered| {
            if hovered && let Some(source) = drag.peek().clone() {
                drop_target.set_if_modified(Some((source, hover_target.clone())));
            }
        })
        .into_element()
    }
}
