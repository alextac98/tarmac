// SPDX-License-Identifier: GPL-3.0-or-later
mod controller;
mod https;
mod os;
mod store;
mod update;

use controller::Controller;
use std::sync::Arc;
use store::{Result, Store, atomic};

fn run() -> Result<()> {
    let store = Store::system();
    match std::env::args().nth(1).as_deref() {
        Some("boot") => {
            let _lock = store.lock()?;
            let message = store.boot()?;
            let message = if !store.run.join("repair").exists() {
                store.boot_receipt()?.unwrap_or(message)
            } else {
                message
            };
            atomic(&store.run.join("status.txt"), message.as_bytes()).map_err(|e| e.to_string())
        }
        Some("serve") => {
            let app = Arc::new(Controller::new(store));
            if app.store.run.join("os-activating").exists()
                || app.store.run.join("os-writing").exists()
                || (app.store.os_pending().exists() && app.store.marker().exists())
            {
                return controller::reboot();
            }
            app.store.resume(&*app)?;
            app.start_trial()?;
            app.refresh();
            https::serve(app)
        }
        Some(action @ ("check" | "fetch" | "fetch-os")) => {
            if !store.marker().exists() || store.lock().is_ok() {
                return Err("No exclusive maintenance session.".into());
            }
            if action == "fetch-os" {
                let result = tarmac_registry::download_os(&store.board()?, &store.data);
                let data = serde_json::to_vec(&result).map_err(|e| e.to_string())?;
                return atomic(&store.run.join("fetch.json"), &data).map_err(|e| e.to_string());
            }
            let result = store.fetch(action == "fetch");
            let data = serde_json::to_vec(&result).map_err(|e| e.to_string())?;
            atomic(&store.run.join("fetch.json"), &data).map_err(|e| e.to_string())
        }
        _ => Err("Usage: tarmac-supervisor boot|serve".into()),
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("Tarmac supervisor: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests;
