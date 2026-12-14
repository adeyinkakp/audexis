use crate::{
    services::AppServices,
    ui::{components::SmoothScroll, hooks::use_library, theme::use_audexis_colors},
};
use audexis_core::database::missing;
use freya::prelude::*;
use std::{collections::HashSet, sync::Arc};

enum Action {
    Locate(i64),
    Scan(Vec<i64>),
    Delete(Vec<i64>),
}

async fn perform(
    action: Action,
    services: Arc<AppServices>,
    runtime: tokio::runtime::Handle,
    mut progress: State<String>,
) -> Result<String, String> {
    let targets = match action {
        Action::Delete(ids) => {
            let count = ids.len();
            let confirm = rfd::AsyncMessageDialog::new()
                .set_title(format!("Delete selected records ({count})?"))
                .set_description("This permanently removes the selected library records, playlist entries and listening history. Audio files stay on disk.")
                .set_buttons(rfd::MessageButtons::YesNo).show().await;
            if confirm != rfd::MessageDialogResult::Yes {
                return Ok(String::new());
            }
            let deleted = runtime
                .spawn(async move {
                    missing::delete_missing_files(&services.library_files, &services.db, &ids).await
                })
                .await
                .map_err(|e| e.to_string())??;
            return Ok(format!("Records deleted: {deleted}"));
        }
        Action::Locate(id) => {
            let Some(file) = rfd::AsyncFileDialog::new()
                .set_title("Locate the audio file")
                .add_filter("Audio", audexis_core::file_watcher::AUDIO_EXTENSIONS)
                .pick_file()
                .await
            else {
                return Ok(String::new());
            };
            vec![(id, file.path().to_owned())]
        }
        Action::Scan(ids) => {
            let Some(folder) = rfd::AsyncFileDialog::new()
                .set_title("Search this folder and its subfolders")
                .pick_folder()
                .await
            else {
                return Ok(String::new());
            };
            let folder = folder.path().to_owned();
            let db = services.db.clone();
            let total = ids.len();
            progress.set(format!("Looking for {total} tracks…"));
            let matches = runtime
                .spawn(async move { missing::locate_missing_files(&db, &ids, folder).await })
                .await
                .map_err(|e| e.to_string())??;
            if matches.is_empty() {
                return Ok(
                    "No unique matches found. Try another folder or relink individual tracks."
                        .into(),
                );
            }
            let confirm = rfd::AsyncMessageDialog::new().set_title(format!("Relink {} of {total} tracks?",matches.len()))
                .set_description("Audexis matched files by checksum, or by filename and available size for older records. Ambiguous matches stay on the list. Already indexed copies will be merged.")
                .set_buttons(rfd::MessageButtons::YesNo).show().await;
            if confirm != rfd::MessageDialogResult::Yes {
                return Ok(String::new());
            }
            matches
        }
    };
    let total = targets.len();
    let mut saved = Vec::new();
    let mut failures = Vec::new();
    for (index, (id, path)) in targets.into_iter().enumerate() {
        progress.set(format!("Relinking {} of {total}…", index + 1));
        let svc = services.clone();
        let result = runtime
            .spawn(async move {
                missing::relink_missing_file(&svc.library_files, &svc.db, id, path).await
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
        match result {
            Ok(_) => saved.push(id),
            Err(error) => {
                tracing::warn!(file_id=id, %error, "Could not relink missing file");
                failures.push(error);
            }
        }
    }
    if let Some(watcher) = &services.watcher {
        watcher.metadata_saved(&saved);
    }
    if let Some(first) = failures.first() {
        return Err(format!("Relinked {} of {total}. {first}", saved.len()));
    }
    Ok(format!("Tracks relinked: {}", saved.len()))
}

#[derive(PartialEq)]
pub struct Missing;
impl Component for Missing {
    fn render(&self) -> impl IntoElement {
        let colors = use_audexis_colors();
        let services = use_consume::<Arc<AppServices>>();
        let runtime = use_consume::<tokio::runtime::Handle>();
        let library = use_library();
        let mut error = use_state(|| None::<String>);
        let mut busy = use_state(|| false);
        let mut selected = use_state(HashSet::<i64>::new);
        let mut progress = use_state(String::new);
        let mut retry = use_state(|| 0u64);
        let key = (library.revision(), *retry.read());
        let action_services = services.clone();
        let action_runtime = runtime.clone();
        let run = EventHandler::new(move |action: Action| {
            if *busy.peek() {
                return;
            }
            let services = action_services.clone();
            let runtime = action_runtime.clone();
            busy.set(true);
            error.set(None);
            progress.set(String::new());
            spawn(async move {
                match perform(action, services, runtime, progress).await {
                    Ok(message) => progress.set(message),
                    Err(message) => {
                        error.set(Some(message));
                        progress.set(String::new());
                    }
                }
                busy.set(false);
                *retry.write() += 1;
            });
        });
        let db = services.db.clone();
        let load_runtime = runtime.clone();
        let mut loader = use_hook(move || {
            FutureTask::create(move || {
                let db = db.clone();
                let runtime = load_runtime.clone();
                async move {
                    runtime
                        .spawn(async move {
                            audexis_core::database::missing::get_missing_files(&db).await
                        })
                        .await
                        .map_err(|e| e.to_string())?
                }
            })
        });
        use_side_effect_with_deps(&key, move |_| {
            if *busy.peek() {
                return;
            }
            loader.cancel();
            loader.start();
        });
        let state = loader.state();
        let mut retained = use_state(|| None);
        let fresh = state.try_as_fulfilled().cloned();
        use_side_effect_with_deps(&fresh, move |result| {
            if let Some(Ok(data)) = result {
                let ids: HashSet<_> = data.iter().map(|file| file.id).collect();
                selected.write().retain(|id| ids.contains(id));
                retained.set_if_modified(Some(Ok::<_, String>(data.clone())));
            }
        });
        let previous = retained.read();
        let result = state.try_as_fulfilled().or(previous.as_ref());
        let mut header = rect()
            .width(Size::fill())
            .padding((20.,24.))
            .spacing(10.)
            .child(
                label()
                    .text("Missing Files")
                    .font_size(24.)
                    .font_weight(FontWeight::BOLD),
            )
            .child(
                label()
                    .text("Select tracks to find them in a folder and its subfolders. Relinking keeps playlists, favorites and listening history.")
                    .font_size(14.)
                    .color(colors.muted_foreground),
            )
            .maybe_child(
                error
                    .read()
                    .clone()
                    .map(|e| label().text(e).color(colors.destructive)),
            );
        if !progress.read().is_empty() {
            header = header.child(
                label()
                    .text(progress.read().clone())
                    .font_size(13.)
                    .color(colors.primary),
            );
        }
        let mut body = rect().width(Size::fill()).padding((0., 24.)).spacing(8.);
        match result {
            None => body = body.child(label().text("Loading missing files…")),
            Some(Err(e)) => {
                body = body.child(
                    Button::new()
                        .child(format!("{e} · Try again"))
                        .on_press(move |_| *retry.write() += 1),
                )
            }
            Some(Ok(files)) => {
                if !files.is_empty() {
                    let all: Vec<_> = files.iter().map(|f| f.id).collect();
                    let chosen: Vec<_> = all
                        .iter()
                        .copied()
                        .filter(|id| selected.read().contains(id))
                        .collect();
                    let all_selected = chosen.len() == all.len();
                    let enabled = !*busy.read() && !chosen.is_empty();
                    let scan = run.clone();
                    let delete = run.clone();
                    let scan_ids = chosen.clone();
                    header = header.child(
                        rect()
                            .horizontal()
                            .width(Size::fill())
                            .content(Content::Flex)
                            .spacing(10.)
                            .cross_align(Alignment::Center)
                            .child(
                                Button::new()
                                    .flat()
                                    .compact()
                                    .enabled(!*busy.read())
                                    .child(if all_selected {
                                        "Clear selection"
                                    } else {
                                        "Select all"
                                    })
                                    .on_press(move |_| {
                                        if all_selected {
                                            selected.write().clear();
                                        } else {
                                            selected.set(all.iter().copied().collect());
                                        }
                                    }),
                            )
                            .child(
                                label()
                                    .text(format!("{} of {} selected", chosen.len(), files.len()))
                                    .width(Size::flex(1.))
                                    .font_size(12.)
                                    .color(colors.muted_foreground),
                            )
                            .child(
                                Button::new()
                                    .filled()
                                    .enabled(enabled)
                                    .child("Find in folder…")
                                    .on_press(move |_| scan.call(Action::Scan(scan_ids.clone()))),
                            )
                            .child(
                                Button::new()
                                    .outline()
                                    .enabled(enabled)
                                    .child("Delete records…")
                                    .on_press(move |_| delete.call(Action::Delete(chosen.clone()))),
                            ),
                    );
                }
                if files.is_empty() {
                    body = body.child(
                        rect()
                            .width(Size::fill())
                            .padding(40.)
                            .center()
                            .corner_radius(16.)
                            .background(colors.surface_subtle)
                            .border(Border::new().width(1.).fill(colors.border))
                            .child(label().text("No missing files"))
                            .child(
                                label()
                                    .text("Every indexed track is currently available.")
                                    .font_size(12.)
                                    .color(colors.muted_foreground),
                            ),
                    );
                }
                for file in files {
                    let id = file.id;
                    let checked = selected.read().contains(&id);
                    let mut row = rect()
                        .key(id)
                        .width(Size::fill())
                        .horizontal()
                        .content(Content::Flex)
                        .spacing(16.)
                        .padding(16.)
                        .corner_radius(16.)
                        .background(if checked {
                            colors.primary_washed
                        } else {
                            colors.surface_overlay
                        })
                        .cross_align(Alignment::Center)
                        .child(
                            Button::new()
                                .flat()
                                .compact()
                                .enabled(!*busy.read())
                                .child(Checkbox::new().selected(checked))
                                .on_press(move |_| {
                                    let mut chosen = selected.write();
                                    if !chosen.remove(&id) {
                                        chosen.insert(id);
                                    }
                                }),
                        )
                        .border(Border::new().width(1.).fill(colors.border))
                        .child(
                            rect()
                                .width(Size::flex(1.))
                                .spacing(6.)
                                .child(label().text(crate::ui::display_text(
                                    if file.title.is_empty() {
                                        file.file_name.clone()
                                    } else {
                                        file.title.clone()
                                    },
                                )))
                                .child(
                                    label()
                                        .text(crate::ui::display_text(file.artist.clone()))
                                        .font_size(12.)
                                        .color(colors.muted_foreground),
                                )
                                .child(
                                    label()
                                        .text(file.path.clone())
                                        .font_size(11.)
                                        .color(colors.content_faint),
                                ),
                        );
                    for delete in [false, true] {
                        let run = run.clone();
                        row = row.child(
                            Button::new()
                                .compact()
                                .flat()
                                .enabled(!*busy.read())
                                .child(if delete { "Delete record" } else { "Relink" })
                                .on_press(move |_| {
                                    run.call(if delete {
                                        Action::Delete(vec![id])
                                    } else {
                                        Action::Locate(id)
                                    })
                                }),
                        );
                    }
                    body = body.child(row);
                }
            }
        }
        rect()
            .expanded()
            .content(Content::Flex)
            .child(header)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(SmoothScroll::new().child(body.child(rect().height(Size::px(80.))))),
            )
    }
}
