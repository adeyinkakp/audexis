use freya::{icons, prelude::*};

use crate::ui::theme::AudexisColors;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Appearance,
    Keyboard,
    Updates,
    MediaTools,
    Plugins,

    Library,
    Cloud,
    Metadata,
    CustomFields,
    Logs,
}

#[derive(PartialEq)]
pub struct Navigation {
    pub section: State<Section>,
    pub colors: AudexisColors,
}

impl Component for Navigation {
    fn render(&self) -> impl IntoElement {
        let colors = self.colors.clone();
        let section = self.section;
        ScrollView::new()
            .width(Size::px(180.0))
            .height(Size::fill())
            .child(
                rect()
                    .width(Size::fill())
                    .padding(16.0)
                    .spacing(8.0)
                    .background(colors.surface_subtle)
                    .child(NavigationItem {
                        label: "Appearance",
                        icon: icons::lucide::palette(),
                        item: Section::Appearance,
                        section,
                        colors: colors.clone(),
                    })
                    .child(NavigationItem {
                        label: "Keyboard",
                        item: Section::Keyboard,
                        icon: icons::lucide::keyboard(),
                        section,
                        colors: colors.clone(),
                    })
                    .child(NavigationItem {
                        label: "Library",
                        item: Section::Library,
                        icon: icons::lucide::folder(),
                        section,
                        colors: colors.clone(),
                    })
                    .child(NavigationItem {
                        label: "Updates",
                        icon: icons::lucide::download(),
                        item: Section::Updates,
                        section,
                        colors: colors.clone(),
                    })
                    .child(NavigationItem {
                        label: "Media tools",
                        item: Section::MediaTools,
                        icon: icons::lucide::download(),
                        section,
                        colors: colors.clone(),
                    })
                    .child(NavigationItem {
                        label: "Plugins",
                        item: Section::Plugins,
                        icon: icons::lucide::puzzle(),
                        section,
                        colors: colors.clone(),
                    })
                    .child(NavigationItem {
                        label: "Cloud",
                        item: Section::Cloud,
                        icon: icons::lucide::cloud(),
                        section,
                        colors: colors.clone(),
                    })
                    .child(NavigationItem {
                        label: "Metadata",
                        icon: icons::lucide::settings_2(),
                        item: Section::Metadata,
                        section,
                        colors: colors.clone(),
                    })
                    .child(NavigationItem {
                        label: "Custom Fields",
                        item: Section::CustomFields,
                        icon: icons::lucide::settings_2(),
                        section,
                        colors: colors.clone(),
                    })
                    .child(NavigationItem {
                        label: "Logs",
                        icon: icons::lucide::file_warning(),
                        item: Section::Logs,
                        section,
                        colors,
                    }),
            )
    }
}

#[derive(PartialEq)]
struct NavigationItem {
    label: &'static str,
    item: Section,
    section: State<Section>,
    colors: AudexisColors,
    icon: Bytes,
}

impl Component for NavigationItem {
    fn render(&self) -> impl IntoElement {
        let selected = *self.section.read() == self.item;
        let mut section = self.section;
        let item = self.item;

        Button::new()
            .flat()
            .width(Size::fill())
            .child(
                rect()
                    .width(Size::fill())
                    .horizontal()
                    .cross_align(Alignment::Center)
                    .spacing(8.0)
                    .padding(Gaps::new_symmetric(0.0, 4.0))
                    .child(
                        rect()
                            .width(Size::px(16.0))
                            .height(Size::px(16.0))
                            .cross_align(Alignment::Center)
                            .main_align(Alignment::Center)
                            .child(
                                SvgViewer::new((self.label, self.icon.clone()))
                                    .width(Size::px(16.0))
                                    .height(Size::px(16.0))
                                    .stroke(if selected {
                                        self.colors.primary
                                    } else {
                                        self.colors.muted_foreground
                                    }),
                            ),
                    )
                    .child(label().text(self.label).font_size(14.)),
            )
            .on_press(move |_| section.set(item))
            .background(if selected {
                self.colors.primary_washed
            } else {
                self.colors.transparent
            })
            .color(if selected {
                self.colors.primary
            } else {
                self.colors.muted_foreground
            })
    }
}

#[derive(PartialEq)]
pub struct Panel {
    pub section: Section,
    pub selected: Section,
    pub child: Element,
}

impl Component for Panel {
    fn render(&self) -> impl IntoElement {
        rect()
            .width(Size::fill())
            .height(if self.section == self.selected {
                Size::fill()
            } else {
                Size::px(0.0)
            })
            .overflow(Overflow::Clip)
            .maybe_child((self.section == self.selected).then(|| self.child.clone()))
    }
}
