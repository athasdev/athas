#[cfg(not(target_family = "wasm"))]
use std::path::PathBuf;

use anyhow::Result;

use crate::Catalog;

#[derive(Clone)]
pub(crate) struct Registry {
    pub base: String,
    #[cfg(not(target_family = "wasm"))]
    cache: Option<PathBuf>,
}

impl Registry {
    pub fn new(base: String, dir: Option<&std::path::Path>) -> Self {
        #[cfg(target_family = "wasm")]
        let _ = dir;
        Self {
            base,
            #[cfg(not(target_family = "wasm"))]
            cache: dir.map(|dir| dir.join("registry-cache.json")),
        }
    }

    fn parse(&self, body: &str) -> Result<Catalog> {
        let catalog = Catalog::from_cdn_json(body, &self.base)?;
        #[cfg(feature = "marketplace-preview")]
        let catalog = if self.base == crate::CDN_BASE_URL { catalog.with_marketplace_preview() } else { catalog };
        #[cfg(not(target_family = "wasm"))]
        let catalog = catalog.for_platform(&crate::installer::platform());
        anyhow::ensure!(!catalog.entries().is_empty(), "no compatible integrations");
        Ok(catalog)
    }

    pub fn cached(&self) -> Option<Catalog> {
        #[cfg(not(target_family = "wasm"))]
        let data = std::fs::read_to_string(self.cache.as_ref()?).ok()?;
        #[cfg(target_family = "wasm")]
        let data = storage()?.get_item("athas.registry.v1").ok()??;
        let (base, body): (String, String) = serde_json::from_str(&data).ok()?;
        if base != self.base {
            return None;
        }
        self.parse(&body).ok()
    }

    fn accept(&self, body: &str) -> Result<Catalog> {
        let catalog = self.parse(body)?;
        let data = serde_json::to_string(&(&self.base, body))?;
        if let Err(error) = self.save(&data) {
            eprintln!("extensions: could not cache registry: {error}");
        }
        Ok(catalog)
    }

    #[cfg(not(target_family = "wasm"))]
    fn save(&self, data: &str) -> Result<()> {
        use std::io::Write;
        let Some(path) = &self.cache else { return Ok(()) };
        let dir = path.parent().unwrap();
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(data.as_bytes())?;
        file.persist(path)?;
        Ok(())
    }

    #[cfg(target_family = "wasm")]
    fn save(&self, data: &str) -> Result<()> {
        if let Some(storage) = storage() {
            storage.set_item("athas.registry.v1", data).map_err(|_| anyhow::anyhow!("browser storage unavailable"))?;
        }
        Ok(())
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn fetch(&self) -> Result<Catalog> {
        let body = crate::installer::get_text(&format!("{}/manifests.json", self.base.trim_end_matches('/')))?;
        self.accept(&body)
    }

    #[cfg(target_family = "wasm")]
    pub async fn fetch(&self) -> Result<Catalog> {
        use wasm_bindgen::JsCast;
        use wasm_bindgen_futures::JsFuture;
        let failed = |_| anyhow::anyhow!("could not load the Athas registry");
        let window = web_sys::window().ok_or_else(|| anyhow::anyhow!("no browser window"))?;
        let url = format!("{}/manifests.json", self.base.trim_end_matches('/'));
        let response: web_sys::Response = JsFuture::from(window.fetch_with_str(&url)).await.map_err(failed)?.dyn_into().map_err(failed)?;
        anyhow::ensure!(response.ok(), "registry HTTP {}", response.status());
        let body = JsFuture::from(response.text().map_err(failed)?).await.map_err(failed)?;
        self.accept(&body.as_string().unwrap_or_default())
    }
}

#[cfg(target_family = "wasm")]
fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_valid_responses_replace_the_last_good_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let source = Registry::new("https://athas.test/extensions".into(), Some(dir.path()));
        assert!(source.cached().is_none());
        let fixture = Catalog::fixture();
        for id in ["athas.skill.debugging", "athas.mcp.github"] {
            let entry = fixture.get(id).unwrap();
            let body = serde_json::json!({ (entry.path.clone()): entry.manifest.as_ref() });
            source.accept(&body.to_string()).unwrap();
            assert!(source.accept("{}").is_err());
            assert!(source.accept("bad json").is_err());
            let restored = source.cached().unwrap();
            assert_eq!(restored.entries().len(), 1);
            assert!(restored.get(id).is_some());
        }
        assert!(Registry::new("https://other.test".into(), Some(dir.path())).cached().is_none());
    }
}
