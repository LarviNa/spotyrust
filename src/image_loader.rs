use eframe::egui::{
    self,
    load::{Bytes, BytesLoadResult, BytesPoll, LoadError},
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::runtime::Handle;
use tokio::sync::Semaphore;

enum Entry {
    Pending,
    Ready(Bytes),
    Failed(String),
}

pub struct ReqwestBytesLoader {
    rt: Handle,
    http: reqwest::Client,
    sem: Arc<Semaphore>,
    cache: Arc<Mutex<HashMap<String, Entry>>>,
}

impl ReqwestBytesLoader {
    pub fn new(rt: Handle) -> Self {
        let http = reqwest::Client::builder()
            .pool_max_idle_per_host(8)
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .unwrap_or_default();
        Self {
            rt,
            http,
            sem: Arc::new(Semaphore::new(12)),
            cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

impl egui::load::BytesLoader for ReqwestBytesLoader {
    fn id(&self) -> &str {
        "spotirust::ReqwestBytesLoader"
    }

    fn load(&self, ctx: &egui::Context, uri: &str) -> BytesLoadResult {
        if !uri.starts_with("http://") && !uri.starts_with("https://") {
            return Err(LoadError::NotSupported);
        }

        {
            let mut guard = self.cache.lock().unwrap();
            if let Some(entry) = guard.get(uri) {
                return match entry {
                    Entry::Pending => Ok(BytesPoll::Pending { size: None }),
                    Entry::Ready(b) => Ok(BytesPoll::Ready {
                        size: None,
                        bytes: b.clone(),
                        mime: None,
                    }),
                    Entry::Failed(e) => Err(LoadError::Loading(e.clone())),
                };
            }
            guard.insert(uri.to_string(), Entry::Pending);
        }

        let url = uri.to_string();
        let http = self.http.clone();
        let sem = Arc::clone(&self.sem);
        let cache = Arc::clone(&self.cache);
        let ctx = ctx.clone();

        self.rt.spawn(async move {
            let _permit = sem.acquire().await;
            let mut last_err = String::from("Error descargando imagen");
            for attempt in 0..3 {
                match http.get(&url).send().await {
                    Ok(resp) if resp.status().is_success() => match resp.bytes().await {
                        Ok(bytes) => {
                            let mut guard = cache.lock().unwrap();
                            guard.insert(url, Entry::Ready(Bytes::from(bytes.to_vec())));
                            ctx.request_repaint();
                            return;
                        }
                        Err(e) => last_err = e.to_string(),
                    },
                    Ok(resp) => {
                        last_err = format!("HTTP {}", resp.status());
                    }
                    Err(e) => {
                        last_err = e.to_string();
                    }
                }
                if attempt < 2 {
                    tokio::time::sleep(std::time::Duration::from_millis(250 * (attempt as u64 + 1)))
                        .await;
                }
            }
            let mut guard = cache.lock().unwrap();
            guard.insert(url, Entry::Failed(last_err));
            ctx.request_repaint();
        });

        Ok(BytesPoll::Pending { size: None })
    }

    fn forget(&self, uri: &str) {
        if let Ok(mut guard) = self.cache.lock() {
            guard.remove(uri);
        }
    }

    fn forget_all(&self) {
        if let Ok(mut guard) = self.cache.lock() {
            guard.clear();
        }
    }

    fn byte_size(&self) -> usize {
        self.cache
            .lock()
            .map(|g| {
                g.values()
                    .map(|e| match e {
                        Entry::Ready(b) => b.len(),
                        _ => 0,
                    })
                    .sum()
            })
            .unwrap_or(0)
    }
}
