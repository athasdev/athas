use std::{collections::HashMap, rc::Rc};

#[cfg(not(target_family = "wasm"))]
use gpui::AppContext as _;
use gpui::{App, Global, SharedString};

#[derive(Default)]
pub struct SandboxInventory {
    accounts: HashMap<String, Rc<Account>>,
    pending: HashMap<String, u64>,
    #[cfg(any(test, not(target_family = "wasm")))]
    generation: u64,
}

impl Global for SandboxInventory {}

pub struct Account {
    pub masked_key: Option<SharedString>,
    pub listed: Result<Vec<sandbox::Listed>, SharedString>,
}

impl Account {
    pub fn key_unavailable(&self) -> bool {
        self.masked_key.is_none() && self.listed.is_err()
    }
}

impl SandboxInventory {
    pub fn get(provider: &str, cx: &App) -> Option<Rc<Account>> {
        cx.try_global::<Self>()?.accounts.get(provider).cloned()
    }

    pub fn publish(provider: &str, account: Account, cx: &mut App) {
        let inventory = cx.default_global::<Self>();
        inventory.pending.remove(provider);
        inventory
            .accounts
            .insert(provider.to_owned(), Rc::new(account));
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn refresh(provider: &str, force: bool, cx: &mut App) {
        use sandbox::providers::{self, Auth};
        let Some(auth @ (Auth::ApiKey | Auth::None)) = providers::auth(provider) else {
            return;
        };
        if !force
            && auth == Auth::ApiKey
            && Self::get(provider, cx).is_some_and(|account| account.key_unavailable())
        {
            return;
        }
        let Some(request) = cx.default_global::<Self>().begin(provider, force) else {
            return;
        };
        let provider = provider.to_owned();
        let fetch = cx.background_spawn(async move {
            let key = if auth == Auth::ApiKey {
                match sandbox::keys::read(&provider) {
                    Ok(key) => key,
                    Err(error) => {
                        return (
                            provider,
                            Account {
                                masked_key: None,
                                listed: Err(error.message.into()),
                            },
                        );
                    }
                }
            } else {
                None
            };
            let listed = match &key {
                Some(key) => providers::with_key(&provider, key)
                    .ok_or_else(|| sandbox::Error::unavailable("Unknown sandbox provider"))
                    .and_then(|client| client.list()),
                None if auth == Auth::None => {
                    providers::connect(&provider).and_then(|client| client.list())
                }
                None => Ok(Vec::new()),
            };
            let masked_key = key.map(|key| sandbox::keys::mask(&key).into());
            (
                provider,
                Account {
                    masked_key,
                    listed: listed.map_err(|error| error.message.into()),
                },
            )
        });
        cx.spawn(async move |cx| {
            let (provider, account) = fetch.await;
            cx.update_global::<Self, _>(|inventory, _| {
                inventory.finish(provider, request, account)
            });
        })
        .detach();
    }

    #[cfg(any(test, not(target_family = "wasm")))]
    fn begin(&mut self, provider: &str, force: bool) -> Option<u64> {
        if !force && self.pending.contains_key(provider) {
            return None;
        }
        self.generation += 1;
        self.pending.insert(provider.to_owned(), self.generation);
        Some(self.generation)
    }

    #[cfg(any(test, not(target_family = "wasm")))]
    fn finish(&mut self, provider: String, request: u64, account: Account) {
        if self.pending.get(&provider) == Some(&request) {
            self.pending.remove(&provider);
            self.accounts.insert(provider, Rc::new(account));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(id: &str) -> Account {
        Account {
            masked_key: Some("masked".into()),
            listed: Ok(vec![sandbox::Listed {
                id: id.to_owned(),
                ..Default::default()
            }]),
        }
    }

    #[test]
    fn refresh_keeps_cached_rows_and_does_not_wait_for_other_providers() {
        let mut inventory = SandboxInventory::default();
        let boat = inventory.begin("boat", false).unwrap();
        let daytona = inventory.begin("daytona", false).unwrap();
        assert_eq!(inventory.begin("boat", false), None);
        inventory.finish("boat".into(), boat, account("bx_a"));
        let old = inventory.begin("boat", false).unwrap();
        assert_eq!(
            inventory.accounts["boat"].listed.as_ref().unwrap()[0].id,
            "bx_a"
        );
        let new = inventory.begin("boat", true).unwrap();
        inventory.finish("boat".into(), new, account("bx_b"));
        inventory.finish("boat".into(), old, account("bx_a"));
        inventory.finish("daytona".into(), daytona, account("dt_a"));
        assert_eq!(
            inventory.accounts["boat"].listed.as_ref().unwrap()[0].id,
            "bx_b"
        );
        assert_eq!(
            inventory.accounts["daytona"].listed.as_ref().unwrap()[0].id,
            "dt_a"
        );
    }

    #[gpui::test]
    fn changing_or_removing_a_key_invalidates_pending_results(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let request = cx
                .default_global::<SandboxInventory>()
                .begin("boat", false)
                .unwrap();
            SandboxInventory::publish("boat", account("new"), cx);
            cx.default_global::<SandboxInventory>()
                .finish("boat".into(), request, account("old"));
            let shared = SandboxInventory::get("boat", cx).unwrap();
            assert_eq!(shared.listed.as_ref().unwrap()[0].id, "new");
            let request = cx
                .default_global::<SandboxInventory>()
                .begin("boat", false)
                .unwrap();
            SandboxInventory::publish(
                "boat",
                Account {
                    masked_key: None,
                    listed: Ok(vec![]),
                },
                cx,
            );
            cx.default_global::<SandboxInventory>()
                .finish("boat".into(), request, account("new"));
            let removed = SandboxInventory::get("boat", cx).unwrap();
            assert!(removed.masked_key.is_none());
            assert!(removed.listed.as_ref().unwrap().is_empty());
        });
    }
}
