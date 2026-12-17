use super::*;
use crate::services::plugins::{
    SearchResult,
    page::{PageEvent, PageNode},
    provider::{MediaTrack, Provider},
};
use crate::ui::routes::Route;
use freya::router::{NavigationTarget, RouterContext};
use std::{collections::BTreeMap, path::Path, time::Duration};

async fn indexed_download(
    pool: &sqlx::SqlitePool,
    path: &Path,
    watcher: Option<&audexis_core::file_watcher::FileWatcher>,
) -> Result<i64, String> {
    let wait = async {
        loop {
            let row = sqlx::query_as::<_, (i64, String, String)>(
                "SELECT id, status, metadata_status FROM files
                 WHERE path = ? AND cloud_connection_id IS NULL AND missing_since IS NULL",
            )
            .bind(path.to_string_lossy().as_ref())
            .fetch_optional(pool)
            .await
            .map_err(|error| error.to_string())?;
            if let Some((id, ref status, ref metadata)) = row {
                if metadata == "failed" {
                    return Err("Audexis could not read the track metadata.".into());
                }
                if status == "ok" {
                    return Ok(id);
                }
            }
            if row.is_none()
                && !path.exists()
                && let Some(id) = watcher.and_then(|w| w.recently_organized(path))
            {
                return Ok(id);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .map_err(|_| "The track is still waiting to appear in the library.".to_string())?
}

#[derive(PartialEq)]
pub struct Search;

impl Component for Search {
    fn render(&self) -> impl IntoElement {
        let services = use_consume::<Arc<AppServices>>();
        let mut selected = use_state(|| None::<usize>);
        let changes = services.plugins.subscribe();
        let mut revision = use_state(|| 0u64);
        use_future(move || {
            let mut changes = changes.clone();
            async move {
                while changes.changed().await.is_ok() {
                    revision.set(*changes.borrow_and_update());
                }
            }
        });
        let _ = revision.read();
        let plugins = services.plugins.active();
        let active = selected
            .read()
            .filter(|key| plugins.iter().any(|p| p.key == *key));
        let library = || LibraryPage {
            kind: Kind::Search,
            initial: None,
        };
        if plugins.iter().all(|p| p.search_label.is_none()) {
            return library().into_element();
        }
        let mut tabs = rect().horizontal().spacing(8.).padding((8., 28.)).child(
            tab(active.is_none())
                .child("Search the library")
                .on_press(move |_| selected.set(None)),
        );
        for plugin in &plugins {
            let index = plugin.key;
            if let Some(label) = &plugin.search_label {
                tabs = tabs.child(
                    tab(active == Some(index))
                        .child(label.clone())
                        .on_press(move |_| selected.set(Some(index))),
                );
            }
        }
        rect()
            .expanded()
            .content(Content::Flex)
            .child(tabs)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(match active {
                        Some(index) => PluginPage { index }.into_element(),
                        None => library().into_element(),
                    }),
            )
            .into_element()
    }
}

#[derive(PartialEq)]
struct PluginPage {
    index: usize,
}
impl Component for PluginPage {
    fn render_key(&self) -> DiffKey {
        (&self.index).into()
    }
    fn render(&self) -> impl IntoElement {
        let services = use_consume::<Arc<AppServices>>();
        let runtime = use_consume::<tokio::runtime::Handle>();
        let index = self.index;
        let Ok(plugin) = services.plugins.get(index) else {
            return label().text("Plugin unavailable").into_element();
        };
        let layout = plugin.layout.as_ref().expect("Registered page layout");
        let inputs = use_hook(|| {
            let mut names = Vec::new();
            layout.inputs(&mut names);
            names
                .into_iter()
                .map(|(name, value)| (name, State::create(value)))
                .collect::<BTreeMap<_, _>>()
        });
        let colors = use_audexis_colors();

        let downloads = plugin.song_downloads;
        let mut provider = use_state(|| {
            plugin
                .providers
                .first()
                .copied()
                .unwrap_or(Provider::SoundCloud)
        });
        let mut roots = use_state(Vec::<String>::new);
        let mut preferred = use_state(|| {
            services
                .user_config
                .lock()
                .ok()
                .and_then(|c| c.download_library_root.clone())
        });
        let mut notice = use_state(|| None::<Result<String, String>>);
        let mut downloading = use_state(|| None::<(String, MediaTrack)>);
        let mut saved = use_state(std::collections::BTreeSet::<(String, MediaTrack)>::new);
        let revision = use_library().revision();
        let pool = services.db.pool.clone();
        let rt = runtime.clone();
        let mut generation = use_state(|| 0u64);
        use_side_effect_with_deps(&revision, move |_| {
            if !downloads {
                return;
            }
            let next = *generation.peek() + 1;
            generation.set(next);
            let pool = pool.clone();
            let job =
                rt.spawn(async move { audexis_core::file_watcher::get_library_roots(&pool).await });
            spawn(async move {
                let result = job
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()));
                if *generation.peek() != next {
                    return;
                }
                match result {
                    Ok(values) => roots.set(values),
                    Err(e) => {
                        roots.set(vec![]);
                        notice.set(Some(Err(e)));
                    }
                }
            });
        });
        let choices = roots.read().clone();
        let dest = preferred
            .read()
            .clone()
            .filter(|p| choices.contains(p))
            .or_else(|| choices.first().cloned());
        let svc = services.clone();
        let rt = runtime.clone();
        let destination = dest.clone();
        let router = RouterContext::get();
        let download = EventHandler::new(move |id: MediaTrack| {
            if downloading.peek().is_some() {
                return;
            }
            let Some(root) = destination.clone() else {
                return;
            };
            notice.set(None);
            downloading.set(Some((root, id)));
        });
        let request = downloading.read().clone();
        use_side_effect_with_deps(&request, move |request| {
            let Some((root, id)) = request.clone() else {
                return;
            };
            let track = id.clone();
            let svc = svc.clone();
            let folder = root.clone();
            let worker = svc.clone();
            let job = rt.spawn(async move {
                worker
                    .plugins
                    .get(index)?
                    .download_result(&worker, track, folder)
                    .await
            });
            let rt = rt.clone();
            spawn(async move {
                let result = job.await.map_err(|e| e.to_string()).and_then(|r| r);
                let name = match result {
                    Ok(name) => name,
                    Err(error) => {
                        downloading.set(None);
                        notice.set(Some(Err(error)));
                        return;
                    }
                };
                saved.write().insert((root.clone(), id));
                notice.set(Some(Ok(format!("Saved {name}. Opening album…"))));
                let path = Path::new(&root).join(&name);
                let indexed = rt.spawn(async move {
                    indexed_download(&svc.db.pool, &path, svc.watcher.as_deref()).await
                });
                let target = indexed.await.map_err(|e| e.to_string()).and_then(|r| r);
                downloading.set(None);
                let opened = target.and_then(|file_id| {
                    router
                        .push(NavigationTarget::<String>::Internal(
                            Route::AlbumForTrack { file_id }.to_string(),
                        ))
                        .map_err(|e| e.to_string())
                });
                if let Err(error) = opened {
                    notice.set(Some(Err(format!("Saved {name} to {root}. {error}"))));
                }
            });
        });
        let mut busy = use_state(|| false);
        let mut results = use_state(|| None::<Result<Vec<SearchResult>, String>>);
        let fields = inputs.clone();
        let host = services.clone();
        let submit = EventHandler::new(move |action: String| {
            if *busy.peek() {
                return;
            }
            let mut values: BTreeMap<String, String> = fields
                .iter()
                .map(|(name, input)| (name.clone(), input.peek().clone()))
                .collect();
            if downloads {
                values.insert("provider".into(), provider.peek().key().into());
            }
            notice.set(None);
            busy.set(true);
            results.set(None);
            let services = host.clone();
            let job = runtime.spawn(async move {
                services
                    .plugins
                    .get(index)?
                    .search(&services, PageEvent { action, values })
                    .await
            });
            spawn(async move {
                results.set(Some(job.await.map_err(|e| e.to_string()).and_then(|r| r)));
                busy.set(false);
            });
        });
        let response = results.read();
        let rows = response.as_ref().and_then(|r| r.as_ref().ok());
        let view = PageView {
            inputs: &inputs,
            submit,
            busy: *busy.read(),
            rows,
            download,
            destination: dest.as_deref(),
            downloads,
            downloading: request.map(|(_, track)| track),
            saved: &saved.read(),
            colors: &colors,
        };
        let mut header = rect().width(Size::fill()).spacing(12.);
        if downloads {
            header = header.child(
                label()
                    .text(plugin.search_label.clone().unwrap_or_default())
                    .font_size(26.)
                    .font_weight(FontWeight::BOLD),
            );
            let mut destination_row = rect()
                .horizontal()
                .width(Size::fill())
                .padding((12., 16.))
                .spacing(12.)
                .cross_align(Alignment::Center)
                .background(colors.surface_subtle)
                .corner_radius(10.)
                .child(
                    SvgViewer::new(lucide::folder())
                        .width(Size::px(18.))
                        .height(Size::px(18.))
                        .stroke(colors.primary),
                )
                .child(
                    label()
                        .text("Download location")
                        .font_weight(FontWeight::BOLD),
                );
            if let Some(path) = &dest {
                let options = choices
                    .iter()
                    .map(|p| {
                        let value = p.clone();
                        let svc = services.clone();
                        MenuItem::new()
                            .selected(p == path)
                            .child(p.clone())
                            .on_press(move |_| {
                                match svc.update_config(|c| {
                                    c.download_library_root = Some(value.clone())
                                }) {
                                    Ok(()) => {
                                        preferred.set(Some(value.clone()));
                                        notice.set(None);
                                    }
                                    Err(e) => notice.set(Some(Err(e.to_string()))),
                                }
                            })
                            .into_element()
                    })
                    .collect::<Vec<_>>();
                let short_name = std::path::Path::new(path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(path);
                destination_row = destination_row.child(
                    Select::new()
                        .selected_item(short_name.to_owned())
                        .children(options),
                );
            } else {
                destination_row = destination_row.child(
                    label()
                        .text("Add a folder in Settings → Library to enable downloads.")
                        .color(colors.muted_foreground),
                );
            }
            if plugin.providers.len() > 1 {
                let active = *provider.read();
                let options = plugin
                    .providers
                    .iter()
                    .copied()
                    .map(|choice| {
                        MenuItem::new()
                            .selected(choice == active)
                            .child(choice.label())
                            .on_press(move |_| {
                                if !*busy.peek() && choice != *provider.peek() {
                                    provider.set(choice);
                                    results.set(None);
                                    notice.set(None);
                                }
                            })
                            .into_element()
                    })
                    .collect::<Vec<_>>();
                header = header.child(
                    rect()
                        .horizontal()
                        .spacing(12.)
                        .cross_align(Alignment::Center)
                        .child(
                            label()
                                .text("Search provider")
                                .font_weight(FontWeight::BOLD),
                        )
                        .child(
                            Select::new()
                                .selected_item(active.label())
                                .children(options),
                        ),
                );
            }
            header = header.child(destination_row);
        }
        let feedback = notice.read().clone();
        ScrollView::new()
            .height(Size::fill())
            .width(Size::fill())
            .child(
                rect()
                    .width(Size::fill())
                    .padding(28.)
                    .spacing(16.)
                    .maybe_child(downloads.then_some(header))
                    .maybe_child(feedback.map(|r| match r {
                        Ok(message) => label().text(message).color(colors.foreground),
                        Err(error) => label().text(error).color(colors.destructive),
                    }))
                    .child(view.render(layout))
                    .maybe_child(
                        view.busy
                            .then(|| label().text("Searching…").color(colors.muted_foreground)),
                    )
                    .maybe_child(
                        response
                            .as_ref()
                            .and_then(|r| r.as_ref().err())
                            .map(|e| label().text(e.clone()).color(colors.destructive)),
                    ),
            )
            .into_element()
    }
}

fn tab(active: bool) -> Button {
    if active {
        Button::new().filled()
    } else {
        Button::new().flat()
    }
}

struct PageView<'a> {
    inputs: &'a BTreeMap<String, State<String>>,
    submit: EventHandler<String>,
    busy: bool,
    rows: Option<&'a Vec<SearchResult>>,
    downloads: bool,
    downloading: Option<MediaTrack>,
    destination: Option<&'a str>,
    saved: &'a std::collections::BTreeSet<(String, MediaTrack)>,
    download: EventHandler<MediaTrack>,
    colors: &'a crate::ui::theme::AudexisColors,
}
impl PageView<'_> {
    fn render(&self, node: &PageNode) -> Element {
        match node {
            PageNode::Row { children }
            | PageNode::Column { children }
            | PageNode::Card { children } => {
                let group = rect().width(Size::fill()).spacing(10.);
                let group = if matches!(node, PageNode::Row { .. }) {
                    group.horizontal()
                } else if matches!(node, PageNode::Card { .. }) {
                    group
                        .background(self.colors.surface_subtle)
                        .corner_radius(12.)
                        .padding(16.)
                } else {
                    group
                };
                group
                    .children(children.iter().map(|child| self.render(child)))
                    .into_element()
            }
            PageNode::Progress { value } => {
                ProgressBar::new(*value).width(Size::fill()).into_element()
            }
            PageNode::Image { data, size } => ImageViewer::new(Bytes::from(data.clone()))
                .width(Size::px(*size as f32))
                .height(Size::px(*size as f32))
                .aspect_ratio(AspectRatio::Max)
                .into_element(),
            PageNode::Dropdown { name, options, .. } => {
                let mut input = self.inputs[name];
                let selected = input.read().clone();
                Select::new()
                    .selected_item(selected.clone())
                    .children(options.iter().map(|option| {
                        let value = option.clone();
                        MenuItem::new()
                            .selected(*option == selected)
                            .child(value.clone())
                            .on_press(move |_| input.set(value.clone()))
                            .into_element()
                    }))
                    .into_element()
            }
            PageNode::Toggle {
                name,
                label: caption,
                ..
            } => {
                let mut input = self.inputs[name];
                let checked = *input.read() == "true";
                Button::new()
                    .flat()
                    .child(
                        rect()
                            .horizontal()
                            .spacing(8.)
                            .child(Checkbox::new().selected(checked))
                            .child(label().text(caption.clone())),
                    )
                    .on_press(move |_| input.set((!checked).to_string()))
                    .into_element()
            }
            PageNode::Text { text } => label().text(text.clone()).into_element(),
            PageNode::Input {
                name,
                placeholder,
                submit,
                ..
            } => {
                let mut input = Input::new(self.inputs[name])
                    .placeholder(placeholder.clone())
                    .width(Size::px(280.));
                if let Some(action) = submit {
                    let callback = self.submit.clone();
                    let action = action.clone();
                    input = input.on_submit(move |_: String| callback.call(action.clone()));
                }
                input.into_element()
            }
            PageNode::Button { label, action } => {
                let callback = self.submit.clone();
                let action = action.clone();
                Button::new()
                    .filled()
                    .enabled(!self.busy)
                    .child(label.clone())
                    .on_press(move |_| callback.call(action.clone()))
                    .into_element()
            }
            PageNode::Results => {
                let mut body = rect().width(Size::fill()).spacing(10.);
                if let Some(rows) = self.rows {
                    if rows.is_empty() {
                        body = body.child(label().text("No matching results."));
                    }
                    if !rows.is_empty() {
                        body = body.child(
                            label()
                                .text(format!("{} results", rows.len()))
                                .font_size(13.)
                                .color(self.colors.muted_foreground),
                        );
                    }
                    for row in rows {
                        let mut card = rect()
                            .width(Size::fill())
                            .horizontal()
                            .content(Content::Flex)
                            .cross_align(Alignment::Center)
                            .padding((12., 16.))
                            .spacing(12.)
                            .corner_radius(10.)
                            .background(self.colors.surface_subtle)
                            .child(
                                rect()
                                    .width(Size::px(36.))
                                    .height(Size::px(36.))
                                    .corner_radius(8.)
                                    .center()
                                    .background(self.colors.primary_washed)
                                    .child(
                                        SvgViewer::new(lucide::music())
                                            .width(Size::px(17.))
                                            .height(Size::px(17.))
                                            .stroke(self.colors.primary),
                                    ),
                            )
                            .child(
                                rect()
                                    .width(Size::flex(1.))
                                    .spacing(3.)
                                    .child(
                                        label()
                                            .text(row.title.clone())
                                            .max_lines(1)
                                            .text_overflow(TextOverflow::Ellipsis)
                                            .font_weight(FontWeight::BOLD),
                                    )
                                    .maybe_child((!row.subtitle.is_empty()).then(|| {
                                        label()
                                            .text(row.subtitle.clone())
                                            .font_size(13.)
                                            .color(self.colors.muted_foreground)
                                    })),
                            );
                        if self.downloads
                            && let Some(id) = row.media.clone().or_else(|| {
                                row.soundcloud_id.map(|id| MediaTrack {
                                    provider: Provider::SoundCloud,
                                    id: id.to_string(),
                                })
                            })
                        {
                            let done = self
                                .destination
                                .is_some_and(|p| self.saved.contains(&(p.to_owned(), id.clone())));
                            let callback = self.download.clone();
                            card = card.child(
                                Button::new()
                                    .outline()
                                    .compact()
                                    .enabled(
                                        self.destination.is_some()
                                            && self.downloading.is_none()
                                            && !done,
                                    )
                                    .child(if self.downloading.as_ref() == Some(&id) {
                                        "Downloading…"
                                    } else if done {
                                        "Saved"
                                    } else {
                                        "Download"
                                    })
                                    .on_press(move |_| callback.call(id.clone())),
                            );
                        }
                        body = body.child(card);
                    }
                }
                body.into_element()
            }
        }
    }
}
