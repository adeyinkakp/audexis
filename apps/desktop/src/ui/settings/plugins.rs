use super::*;
use crate::services::plugins::store::{Change, Package, Values};
use serde_json::Value;

#[derive(PartialEq)]
pub(super) struct PluginsPanel;

fn confirmation(services: &AppServices, change: &Change) -> (Option<(String, String)>, String) {
    match change {
        Change::Install(p) => {
            let old = services.plugins.snapshot().installed.remove(&p.info.id);
            let verb = if old.is_some() { "Update" } else { "Install" };
            let mut description = format!("{}\n\n{}", p.info.description, access(p));
            if let Some(previous) = old {
                let prior = previous.package.info.access();
                let added = p
                    .info
                    .access()
                    .into_iter()
                    .filter(|s| !prior.contains(s))
                    .collect::<Vec<_>>();
                if !added.is_empty() {
                    description
                        .push_str(&format!("\n\nNew access requested\n{}", added.join("\n")));
                }
            }
            let title = format!("{verb} {} {}?", p.info.name, p.info.version);
            let message = format!("{} {} installed.", p.info.name, p.info.version);
            (Some((title, description)), message)
        }
        Change::Remove(id) => {
            let description = "This removes the plugin, settings and private storage. Downloaded songs stay in your library.";
            (
                Some((format!("Uninstall {id}?"), description.into())),
                "Plugin uninstalled.".into(),
            )
        }
        Change::Refresh => (None, "Store refreshed.".into()),
        Change::Save(..) => (None, "Preferences saved.".into()),
        Change::Enable(_, true) => (None, "Plugin enabled.".into()),
        Change::Enable(_, false) => (None, "Plugin disabled.".into()),
    }
}

fn access(p: &Package) -> String {
    let mut lines = p.info.access();
    lines.push("STotr settings".into());
    lines
        .into_iter()
        .map(|s| format!("• {s}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn tab(active: bool) -> Button {
    if active {
        Button::new().filled()
    } else {
        Button::new().flat()
    }
}

impl Component for PluginsPanel {
    fn render(&self) -> impl IntoElement {
        let colors = use_audexis_colors();
        let services = use_consume::<Arc<AppServices>>();
        let runtime = use_consume::<Handle>();
        let mut browse = use_state(|| false);
        let mut opened = use_state(|| None::<String>);
        let mut busy = use_state(|| false);
        let mut status = use_state(|| None::<Result<String, String>>);
        let mut revision = use_state(|| 0u64);
        let mut checked = use_state(|| false);
        let query = use_state(String::new);
        let snapshot = services.plugins.snapshot();
        let run = EventHandler::new(move |change: Change| {
            if *busy.peek() {
                return;
            }
            busy.set(true);
            status.set(None);
            let services = services.clone();
            let rt = runtime.clone();
            spawn(async move {
                let (prompt, message) = confirmation(&services, &change);
                if let Some((title, description)) = prompt {
                    let answer = rfd::AsyncMessageDialog::new()
                        .set_title(title)
                        .set_description(description)
                        .set_buttons(rfd::MessageButtons::YesNo)
                        .show()
                        .await;
                    if answer != rfd::MessageDialogResult::Yes {
                        busy.set(false);
                        return;
                    }
                }
                let refreshing = matches!(change, Change::Refresh);
                let result = rt
                    .spawn_blocking(move || services.plugins.change(change))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r);
                if let Err(error) = &result {
                    tracing::warn!(target:"audexis::plugins",%error,"Plugin store action failed");
                }
                if result.is_ok() {
                    *revision.write() += 1;
                }
                status.set(Some(result.map(|_| message).map_err(|e| {
                    if refreshing {
                        format!("Showing the last available catalog. {e}")
                    } else {
                        e
                    }
                })));
                busy.set(false);
            });
        });
        let browsing = *browse.read();
        let disabled = *busy.read();
        let mut list = rect().width(Size::fill()).spacing(12.);
        let mut packages: Vec<_> = if browsing {
            snapshot.available.iter().collect()
        } else {
            snapshot
                .installed
                .values()
                .map(|item| &item.package)
                .collect()
        };
        let filter = query.read().trim().to_lowercase();
        packages.retain(|p| {
            format!("{} {} {}", p.info.name, p.info.description, p.info.id)
                .to_lowercase()
                .contains(&filter)
        });
        if packages.is_empty() {
            list = list.child(
                label()
                    .text(if !filter.is_empty() {
                        "No matching plugins."
                    } else if browsing {
                        "No plugins available."
                    } else {
                        "No plugins installed. Open Browse to find one."
                    })
                    .color(colors.muted_foreground),
            );
        }
        for p in packages {
            let id = p.info.id.clone();
            let current = snapshot.installed.get(&id);
            let available = snapshot.available.iter().find(|other| other.info.id == id);
            let update =
                current.and_then(|item| available.filter(|other| other.newer_than(&item.package)));
            let expanded = opened.read().as_ref() == Some(&id);
            let details_id = id.clone();
            let mut buttons = rect()
                .horizontal()
                .spacing(8.)
                .cross_align(Alignment::Center)
                .child(
                    Button::new()
                        .compact()
                        .outline()
                        .child(if expanded { "Close details" } else { "Details" })
                        .on_press(move |_| opened.set((!expanded).then(|| details_id.clone()))),
                );
            if current.is_none() || update.is_some() {
                let candidate = update.unwrap_or(p).clone();
                let callback = run.clone();
                buttons = buttons.child(
                    Button::new()
                        .compact()
                        .filled()
                        .enabled(!disabled)
                        .child(if update.is_some() {
                            format!("Update to {}", candidate.info.version)
                        } else {
                            "Install".to_owned()
                        })
                        .on_press(move |_| {
                            callback.call(Change::Install(Box::new(candidate.clone())))
                        }),
                );
            }
            if let Some(item) = current
                && !browsing
            {
                let enable = !item.enabled;
                let key = id.clone();
                let callback = run.clone();
                buttons = buttons.child(
                    Button::new()
                        .compact()
                        .outline()
                        .enabled(!disabled)
                        .child(if enable { "Enable" } else { "Disable" })
                        .on_press(move |_| callback.call(Change::Enable(key.clone(), enable))),
                );
                let callback = run.clone();
                let key = id.clone();
                buttons = buttons.child(
                    Button::new()
                        .compact()
                        .flat()
                        .enabled(!disabled)
                        .child("Uninstall")
                        .color(colors.destructive)
                        .on_press(move |_| callback.call(Change::Remove(key.clone()))),
                );
            }
            let badge = match current {
                None => "Available",
                Some(item) if item.error.is_some() => "Load failed",
                Some(item) if !item.enabled => "Disabled",
                Some(_) if browsing => "Installed",
                Some(_) => "Enabled",
            };
            let mut card = rect()
                .key(id.clone())
                .width(Size::fill())
                .padding(16.)
                .spacing(10.)
                .corner_radius(12.)
                .background(colors.surface_subtle)
                .child(
                    rect()
                        .horizontal()
                        .width(Size::fill())
                        .content(Content::Flex)
                        .spacing(10.)
                        .cross_align(Alignment::Center)
                        .child(
                            SvgViewer::new(freya::icons::lucide::puzzle())
                                .width(Size::px(20.))
                                .height(Size::px(20.))
                                .stroke(colors.primary),
                        )
                        .child(
                            label()
                                .text(p.info.name.clone())
                                .font_size(17.)
                                .font_weight(FontWeight::BOLD)
                                .width(Size::flex(1.)),
                        )
                        .child(
                            label()
                                .text(format!("v{}", p.info.version))
                                .font_size(12.)
                                .color(colors.muted_foreground),
                        )
                        .child(label().text(badge).font_size(12.).color(colors.primary)),
                )
                .child(
                    label()
                        .text(p.info.description.clone())
                        .color(colors.muted_foreground),
                )
                .maybe_child(
                    current
                        .and_then(|x| x.error.clone())
                        .map(|e| label().text(e).color(colors.destructive)),
                )
                .child(buttons);
            if expanded {
                card = card
                    .child(
                        label()
                            .text("Permissions and requirements")
                            .font_weight(FontWeight::BOLD),
                    )
                    .child(label().text(access(p)).font_size(13.));
                if !browsing
                    && let Some(item) = current
                    && !p.info.settings.is_empty()
                {
                    card = card.child(PreferencesForm {
                        package: p.clone(),
                        values: item.settings.clone(),
                        revision: *revision.read(),
                        busy: disabled,
                        run: run.clone(),
                    });
                }
                for line in p.readme().lines().map(str::trim).filter(|s| !s.is_empty()) {
                    let heading = line.starts_with('#');
                    let text = line.trim_start_matches('#').trim().replacen(
                        "- ",
                        "• ",
                        usize::from(line.starts_with("- ")),
                    );
                    let mut row = label().text(text).width(Size::fill()).font_size(13.);
                    if heading {
                        row = row
                            .font_size(if line.starts_with("# ") { 18. } else { 15. })
                            .font_weight(FontWeight::BOLD);
                    }
                    card = card.child(row);
                }
            }
            list = list.child(card);
        }
        let callback = run.clone();
        let refresh = run.clone();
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
                    .child(
                        label()
                            .text("Plugins")
                            .width(Size::flex(1.))
                            .font_size(22.)
                            .font_weight(FontWeight::BOLD),
                    )
                    .child(
                        Button::new()
                            .compact()
                            .outline()
                            .enabled(!disabled)
                            .child("Check for updates")
                            .on_press(move |_| {
                                checked.set(true);
                                refresh.call(Change::Refresh)
                            }),
                    ),
            )
            .child(
                rect()
                    .horizontal()
                    .content(Content::Flex)
                    .width(Size::fill())
                    .spacing(8.)
                    .child(tab(!browsing).child("Installed").on_press(move |_| {
                        browse.set(false);
                        opened.set(None);
                        status.set(None)
                    }))
                    .child(tab(browsing).child("Browse").on_press(move |_| {
                        browse.set(true);
                        opened.set(None);
                        status.set(None);
                        if !*checked.peek() && !*busy.peek() {
                            checked.set(true);
                            callback.call(Change::Refresh)
                        }
                    }))
                    .child(
                        Input::new(query)
                            .placeholder("Search plugins")
                            .width(Size::flex(1.)),
                    ),
            )
            .maybe_child(disabled.then(|| label().text("Working…").color(colors.muted_foreground)))
            .maybe_child(status.read().clone().map(|result| match result {
                Ok(msg) => label().text(msg).color(colors.primary),
                Err(e) => label().text(e).color(colors.destructive),
            }))
            .children(
                snapshot
                    .errors
                    .into_iter()
                    .map(|msg| label().text(msg).color(colors.destructive).into_element()),
            )
            .child(
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(list),
            )
    }
}

#[derive(PartialEq)]
struct PreferencesForm {
    package: Package,
    values: Values,
    revision: u64,
    busy: bool,
    run: EventHandler<Change>,
}
impl Component for PreferencesForm {
    fn render_key(&self) -> DiffKey {
        (&(&self.package.info.id, self.revision)).into()
    }
    fn render(&self) -> impl IntoElement {
        let fields = use_hook(|| {
            self.values
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        State::create(
                            v.as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| v.to_string()),
                        ),
                    )
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        });
        let mut form = rect()
            .width(Size::fill())
            .spacing(8.)
            .child(label().text("Preferences").font_weight(FontWeight::BOLD));
        for field in &self.package.info.settings {
            let mut state = fields[&field.key];
            let value = state.read().clone();
            let control = if field.default.is_boolean() {
                let enabled = value == "true";
                Button::new()
                    .flat()
                    .compact()
                    .child(Checkbox::new().selected(enabled))
                    .on_press(move |_| state.set((!enabled).to_string()))
                    .into_element()
            } else if !field.options.is_empty() {
                Select::new()
                    .selected_item(value.clone())
                    .children(field.options.iter().map(|opt| {
                        let choice = opt.clone();
                        MenuItem::new()
                            .selected(*opt == value)
                            .child(choice.clone())
                            .on_press(move |_| state.set(choice.clone()))
                            .into_element()
                    }))
                    .into_element()
            } else {
                Input::new(state).width(Size::px(175.)).into_element()
            };
            form = form.child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .child(label().text(field.label.clone()).width(Size::flex(1.)))
                    .child(control),
            );
        }
        let callback = self.run.clone();
        let id = self.package.info.id.clone();
        let schema = self.package.info.settings.clone();
        form.child(
            Button::new()
                .outline()
                .compact()
                .enabled(!self.busy)
                .child("Save preferences")
                .on_press(move |_| {
                    let values = schema
                        .iter()
                        .map(|field| {
                            let value = fields[&field.key].peek().clone();
                            (
                                field.key.clone(),
                                if field.default.is_boolean() {
                                    Value::Bool(value == "true")
                                } else {
                                    Value::String(value)
                                },
                            )
                        })
                        .collect();
                    callback.call(Change::Save(id.clone(), values))
                }),
        )
    }
}
