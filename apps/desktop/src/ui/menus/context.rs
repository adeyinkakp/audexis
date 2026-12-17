use super::*;

pub(crate) struct MenuOptions {
    pub playlist: Option<PlaylistOccurrence>,
    pub busy: State<bool>,
}

pub(crate) fn open(
    event: Event<PressEventData>,
    target: MediaTarget,
    playback: Playback,
    services: Arc<AppServices>,
    runtime: tokio::runtime::Handle,
    router: Option<RouterContext>,
    options: MenuOptions,
) {
    let MenuOptions { playlist, mut busy } = options;
    if *busy.peek() {
        return;
    }
    busy.set(true);
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let platform = Platform::get();
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    drop(event);
    spawn(async move {
        let ids = tracks(&target).into_iter().map(|t| t.0).collect::<Vec<_>>();
        let db = services.db.clone();
        let cloud = services.cloud_context().ok();
        let state = runtime
            .spawn(async move {
                if let Some(context) = cloud {
                    context
                        .reconcile_downloads()
                        .await
                        .map_err(|e| e.to_string())?;
                }
                db.media_menu_state(&ids).await.map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
        let mut items = entries(
            &target,
            playback.available(),
            &state,
            playlist,
            router.is_some(),
        );
        let plugins = services.plugins.active();
        if matches!(tracks(&target).as_slice(), [(id, _)] if *id > 0)
            && plugins.iter().any(|p| p.label.is_some())
        {
            items.push(Entry::separator());
            for plugin in &plugins {
                if let Some(label) = &plugin.label {
                    items.push(Entry::item(label, Action::Plugin(plugin.key), true));
                }
            }
        }
        if let Err(message) = &state {
            let mut error = playback.error;
            error.set(Some(format!("Could not load menu options: {message}")));
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            let (tx, rx) = tokio::sync::oneshot::channel();
            platform.with_window(Platform::window_id(), move |window| {
                let _ = tx.send(native_popup(window, items));
            });
            let result = match rx.await {
                Ok(Ok(Some(action))) => {
                    dispatch(
                        action, &target, &playback, services, runtime, router, playlist,
                    )
                    .await
                }
                Ok(Ok(None)) => Ok(()),
                other => Err(format!("Could not open context menu: {other:?}")),
            };
            if let Err(message) = result {
                let mut error = playback.error;
                error.set(Some(message));
            }
            busy.set(false);
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let menu = Menu::new().children(items.into_iter().map(|entry| {
                fallback_item(
                    entry,
                    target.clone(),
                    playback.clone(),
                    services.clone(),
                    runtime.clone(),
                    router.clone(),
                    playlist,
                    busy,
                )
            }));
            ContextMenu::open_from_event(&event, menu);
            busy.set(false);
        }
    });
}
