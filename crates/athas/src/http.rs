//! The HTTP client GPUI loads remote images with (commit authors' pictures, extension icons):
//! GET requests on a small pool of threads, through the rustls `ureq` build the app already uses.

use std::{
    sync::{Arc, LazyLock, Mutex, mpsc},
    time::Duration,
};

use futures::{FutureExt as _, channel::oneshot, future::BoxFuture};
use http_client::{AsyncBody, HttpClient, Method, Request, Response, Url, http::HeaderValue};

pub struct ImageHttpClient {
    user_agent: HeaderValue,
}

impl ImageHttpClient {
    pub fn new() -> Arc<Self> {
        Arc::new(Self { user_agent: HeaderValue::from_static(concat!("Athas/", env!("CARGO_PKG_VERSION"))) })
    }
}

/// At most this many pictures load at once; a long list of authors queues rather than starting
/// a thread per row.
const WORKERS: usize = 6;

type Job = Box<dyn FnOnce() + Send>;

/// The pool's queue: `WORKERS` threads take jobs off it for the life of the app.
static QUEUE: LazyLock<Mutex<mpsc::Sender<Job>>> = LazyLock::new(|| {
    let (sender, receiver) = mpsc::channel::<Job>();
    let receiver = Arc::new(Mutex::new(receiver));
    for index in 0..WORKERS {
        let receiver = receiver.clone();
        let _ = std::thread::Builder::new().name(format!("image-http-{index}")).spawn(move || {
            loop {
                let job = match receiver.lock() {
                    Ok(receiver) => receiver.recv(),
                    Err(_) => return,
                };
                match job {
                    Ok(job) => job(),
                    Err(_) => return,
                }
            }
        });
    }
    Mutex::new(sender)
});

/// One agent for every request, with a deadline: a server that never answers frees its worker.
static AGENT: LazyLock<ureq::Agent> =
    LazyLock::new(|| ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(30))).build().into());

fn get(uri: &str, user_agent: &str) -> anyhow::Result<Response<AsyncBody>> {
    let mut response = AGENT.get(uri).header("User-Agent", user_agent).call()?;
    let status = response.status().as_u16();
    let bytes = response.body_mut().read_to_vec()?;
    Ok(Response::builder().status(status).body(AsyncBody::from(bytes))?)
}

impl HttpClient for ImageHttpClient {
    fn user_agent(&self) -> Option<&HeaderValue> {
        Some(&self.user_agent)
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(&self, request: Request<AsyncBody>) -> BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        if request.method() != Method::GET {
            return async { Err(anyhow::anyhow!("only GET requests are supported")) }.boxed();
        }
        let uri = request.uri().to_string();
        let user_agent = self.user_agent.to_str().unwrap_or("Athas").to_string();
        let (sender, receiver) = oneshot::channel();
        let job: Job = Box::new(move || {
            let _ = sender.send(get(&uri, &user_agent));
        });
        if let Ok(queue) = QUEUE.lock() {
            let _ = queue.send(job);
        }
        async move { receiver.await.map_err(|_| anyhow::anyhow!("request cancelled"))? }.boxed()
    }
}
