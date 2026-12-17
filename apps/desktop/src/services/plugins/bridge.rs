use super::*;
use rquickjs::{Ctx, Exception};
use std::path::PathBuf;
use tokio::sync::broadcast;

pub struct Bridge(Rc<Cell<usize>>);
impl Bridge {
    pub fn reset(&self) {
        self.0.set(0)
    }
}

pub fn install<'js>(
    ctx: &Ctx<'js>,
    id: &str,
    settings: Values,
    path: PathBuf,
    notify: bool,
    notices: broadcast::Sender<String>,
    active: Arc<AtomicBool>,
) -> rquickjs::Result<Bridge> {
    let api: Object = ctx.globals().get("audexis")?;
    let settings = serde_json::to_string(&settings).unwrap();
    api.set("settings", ctx.json_parse(settings)?)?;
    let quota = Rc::new(Cell::new(0usize));
    let count = quota.clone();
    let plugin = id.to_string();
    ctx.globals().set(
        "__log",
        Function::new(ctx.clone(), move |kind: String, message: String| {
            if count.get() >= 32 {
                return;
            }
            count.set(count.get() + 1);
            let message = message.chars().take(2048).collect::<String>();
            match kind.as_str() {
                "error" => tracing::error!(%plugin,"{message}"),
                "warn" => tracing::warn!(%plugin,"{message}"),
                _ => tracing::info!(%plugin,"{message}"),
            }
        })?,
    )?;
    let data = if path.exists() {
        store::local(&path, 65536).map_err(|e| Exception::throw_message(ctx, &e))?
    } else {
        "{}".to_string()
    };
    ctx.globals().set("__data", ctx.json_parse(data)?)?;
    let count = quota.clone();
    let live = active.clone();
    ctx.globals().set(
        "__save",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, data: String| {
            if !live.load(Ordering::Acquire) || data.len() > 65536 || count.get() >= 32 {
                return Err(Exception::throw_message(
                    &ctx,
                    "Plugin storage quota exceeded or plugin disabled",
                ));
            }
            count.set(count.get() + 1);
            store::atomic(&path, data.as_bytes()).map_err(|e| Exception::throw_message(&ctx, &e))
        })?,
    )?;
    let plugin = id.to_string();
    let count = quota.clone();
    api.set(
        "notify",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, message: String| {
            if !notify {
                return Err(Exception::throw_message(
                    &ctx,
                    "Missing notifications permission",
                ));
            }
            if active.load(Ordering::Acquire) && count.get() < 32 {
                count.set(count.get() + 1);
                let _ = notices.send(format!(
                    "{plugin} · {}",
                    message.chars().take(200).collect::<String>()
                ));
            }
            Ok::<_, rquickjs::Error>(())
        })?,
    )?;
    Ok(Bridge(quota))
}
