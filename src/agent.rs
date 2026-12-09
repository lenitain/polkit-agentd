use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use tokio::sync::{Mutex, Semaphore, watch};
use zbus::zvariant::OwnedValue;
use zeroize::Zeroizing;

use crate::config::Config;
use crate::error::AuthError;
use crate::helper::{HelperEvent, HelperSession};
use crate::ipc::{ActionInfo, DaemonMessage, DoneResult, IdentityInfo, UiMessage, UiServer};
use crate::proc;
use crate::session;
use crate::ui::UiProcess;

pub struct BeginRequest {
    pub id: String,
    pub action_id: String,
    pub message: String,
    pub icon_name: String,
    pub details: BTreeMap<String, String>,
    pub cookie: String,
    pub identities: Vec<IdentityInfo>,
}

struct Inner {
    permits: Semaphore,
    pending: Mutex<HashMap<String, watch::Sender<bool>>>,
    waiting: AtomicUsize,
    next_id: AtomicUsize,
    config: Config,
    ui_server: UiServer,
}

#[derive(Clone)]
pub struct AgentHandle {
    inner: Arc<Inner>,
}

impl AgentHandle {
    pub fn new(config: Config, ui_server: UiServer) -> Self {
        Self {
            inner: Arc::new(Inner {
                permits: Semaphore::new(1),
                pending: Mutex::new(HashMap::new()),
                waiting: AtomicUsize::new(0),
                next_id: AtomicUsize::new(1),
                config,
                ui_server,
            }),
        }
    }

    pub async fn begin(&self, mut request: BeginRequest) -> std::result::Result<(), AuthError> {
        request.id = format!(
            "{}-{}",
            std::process::id(),
            self.inner.next_id.fetch_add(1, Ordering::SeqCst)
        );

        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        {
            let mut pending = self.inner.pending.lock().await;
            if pending.contains_key(&request.cookie) {
                return Err(AuthError::failed(
                    "a request with this cookie is already pending",
                ));
            }
            pending.insert(request.cookie.clone(), cancel_tx);
        }

        self.inner.waiting.fetch_add(1, Ordering::SeqCst);
        let permit = tokio::select! {
            permit = self.inner.permits.acquire() => match permit {
                Ok(permit) => permit,
                Err(_) => {
                    self.inner.pending.lock().await.remove(&request.cookie);
                    self.inner.waiting.fetch_sub(1, Ordering::SeqCst);
                    return Err(AuthError::failed("polkit-agentd is shutting down"));
                }
            },
            _ = cancel_rx.changed() => {
                self.inner.pending.lock().await.remove(&request.cookie);
                self.inner.waiting.fetch_sub(1, Ordering::SeqCst);
                return Err(AuthError::cancelled("authentication was cancelled"));
            }
        };
        self.inner.waiting.fetch_sub(1, Ordering::SeqCst);

        let result = if *cancel_rx.borrow() {
            Err(AuthError::cancelled("authentication was cancelled"))
        } else {
            run_request(&self.inner, &mut request, cancel_rx).await
        };

        self.inner.pending.lock().await.remove(&request.cookie);
        drop(permit);
        result
    }

    pub async fn cancel(&self, cookie: &str) {
        let pending = self.inner.pending.lock().await;
        if let Some(sender) = pending.get(cookie) {
            let _ = sender.send(true);
        }
    }

    pub async fn shutdown(&self) {
        let pending = self.inner.pending.lock().await;
        for sender in pending.values() {
            let _ = sender.send(true);
        }
    }
}

async fn run_request(
    inner: &Inner,
    request: &mut BeginRequest,
    mut cancel: watch::Receiver<bool>,
) -> std::result::Result<(), AuthError> {
    let mut ui = UiProcess::start(&inner.config.ui, &inner.ui_server)
        .await
        .map_err(|err| AuthError::failed(format!("cannot start the authentication UI: {err}")))?;

    if *cancel.borrow() {
        let _ = ui
            .finish(Some(done_message(
                &request.id,
                DoneResult::Cancelled,
                Some("authentication was cancelled".to_owned()),
            )))
            .await;
        return Err(AuthError::cancelled("authentication was cancelled"));
    }

    let pending = inner.waiting.load(Ordering::SeqCst);
    let (caller, subject) = proc::from_details(&request.details);
    let auth_request = DaemonMessage::AuthRequest {
        id: request.id.clone(),
        action: ActionInfo {
            id: std::mem::take(&mut request.action_id),
            message: std::mem::take(&mut request.message),
            icon_name: std::mem::take(&mut request.icon_name),
        },
        details: std::mem::take(&mut request.details),
        caller,
        subject,
        identities: request.identities.clone(),
        attempt: 1,
        max_attempts: max_attempts(inner),
        pending,
    };
    if let Err(err) = ui.send(&auth_request).await {
        let _ = ui
            .finish(Some(done_message(
                &request.id,
                DoneResult::Error,
                Some(format!("cannot send auth_request: {err}")),
            )))
            .await;
        return Err(AuthError::failed(format!(
            "cannot send auth_request: {err}"
        )));
    }
    drop(auth_request);

    let identity = match wait_for_identity(&mut ui, request, &mut cancel).await {
        Ok(identity) => identity,
        Err(err) => {
            let result = if matches!(err, AuthError::Cancelled(_)) {
                DoneResult::Cancelled
            } else {
                DoneResult::Error
            };
            let _ = ui
                .finish(Some(done_message(
                    &request.id,
                    result,
                    Some(auth_error_text(&err)),
                )))
                .await;
            return Err(err);
        }
    };

    let username = match identity.username.clone() {
        Some(username) => username,
        None => match session::username_for_uid(identity.uid) {
            Some(username) => username,
            None => {
                let message = format!("no username for uid {}", identity.uid);
                let _ = ui
                    .finish(Some(done_message(
                        &request.id,
                        DoneResult::Error,
                        Some(message.clone()),
                    )))
                    .await;
                return Err(AuthError::failed(message));
            }
        },
    };

    let max_attempts = max_attempts(inner);
    let mut attempt = 1u32;

    loop {
        let mut helper =
            match HelperSession::open(&inner.config.helper, &username, &request.cookie).await {
                Ok(helper) => helper,
                Err(err) => {
                    let message = format!("cannot start polkit-agent-helper-1: {err}");
                    let _ = ui
                        .finish(Some(done_message(
                            &request.id,
                            DoneResult::Error,
                            Some(message.clone()),
                        )))
                        .await;
                    return Err(AuthError::failed(message));
                }
            };

        loop {
            tokio::select! {
                _ = cancel.changed() => {
                    helper.cancel().await;
                    let _ = ui.finish(Some(done_message(
                        &request.id,
                        DoneResult::Cancelled,
                        Some("authentication was cancelled".to_owned()),
                    ))).await;
                    return Err(AuthError::cancelled("authentication was cancelled"));
                }
                event = helper.next_event() => {
                    match event {
                        Ok(HelperEvent::Prompt { text, echo }) => {
                            if let Err(err) = ui.send(&DaemonMessage::Prompt {
                                id: request.id.clone(),
                                text,
                                echo,
                                attempt,
                                max_attempts,
                            }).await {
                                helper.cancel().await;
                                let _ = ui.finish(Some(done_message(
                                    &request.id,
                                    DoneResult::Error,
                                    Some(format!("cannot send prompt: {err}")),
                                ))).await;
                                return Err(AuthError::failed(format!("cannot send prompt: {err}")));
                            }
                            let response = match wait_for_response(&mut ui, request, &mut cancel).await {
                                Ok(response) => response,
                                Err(err) => {
                                    helper.cancel().await;
                                    let result = if matches!(err, AuthError::Cancelled(_)) {
                                        DoneResult::Cancelled
                                    } else {
                                        DoneResult::Error
                                    };
                                    let _ = ui.finish(Some(done_message(
                                        &request.id,
                                        result,
                                        Some(auth_error_text(&err)),
                                    ))).await;
                                    return Err(err);
                                }
                            };
                            if let Err(err) = helper.respond(&response).await {
                                helper.cancel().await;
                                let message = format!("cannot respond to PAM: {err}");
                                let _ = ui.finish(Some(done_message(
                                    &request.id,
                                    DoneResult::Error,
                                    Some(message.clone()),
                                ))).await;
                                return Err(AuthError::failed(message));
                            }
                        }
                        Ok(HelperEvent::Info(text)) => {
                            let _ = ui.send(&DaemonMessage::Info {
                                id: request.id.clone(),
                                text,
                            }).await;
                        }
                        Ok(HelperEvent::Error(text)) => {
                            let _ = ui.send(&DaemonMessage::Error {
                                id: request.id.clone(),
                                text,
                                attempt,
                                max_attempts,
                            }).await;
                        }
                        Ok(HelperEvent::Success) => {
                            let _ = ui.finish(Some(done_message(
                                &request.id,
                                DoneResult::Success,
                                None,
                            ))).await;
                            return Ok(());
                        }
                        Ok(HelperEvent::Failure) | Ok(HelperEvent::Eof) => {
                            break;
                        }
                        Err(err) => {
                            crate::log::warn(format!("helper protocol error: {err}"));
                            break;
                        }
                    }
                }
                message = ui.recv() => {
                    match message {
                        Ok(Some(UiMessage::Cancel { .. })) | Ok(None) => {
                            helper.cancel().await;
                            let _ = ui.finish(Some(done_message(
                                &request.id,
                                DoneResult::Cancelled,
                                Some("the user cancelled authentication".to_owned()),
                            ))).await;
                            return Err(AuthError::cancelled("authentication dialog was dismissed"));
                        }
                        Ok(Some(other)) => {
                            helper.cancel().await;
                            let message = format!("unexpected UI message: {other:?}");
                            let _ = ui.finish(Some(done_message(
                                &request.id,
                                DoneResult::Error,
                                Some(message.clone()),
                            ))).await;
                            return Err(AuthError::failed(message));
                        }
                        Err(err) => {
                            helper.cancel().await;
                            let message = format!("UI protocol error: {err}");
                            let _ = ui.finish(Some(done_message(
                                &request.id,
                                DoneResult::Error,
                                Some(message.clone()),
                            ))).await;
                            return Err(AuthError::failed(message));
                        }
                    }
                }
            }
        }

        drop(helper);

        if attempt >= max_attempts {
            let _ = ui
                .finish(Some(done_message(
                    &request.id,
                    DoneResult::Failure,
                    Some("authentication failed".to_owned()),
                )))
                .await;
            return Ok(());
        }

        attempt += 1;
        let _ = ui
            .send(&DaemonMessage::Error {
                id: request.id.clone(),
                text: "Authentication failure".to_owned(),
                attempt,
                max_attempts,
            })
            .await;
    }
}

async fn wait_for_identity(
    ui: &mut UiProcess,
    request: &BeginRequest,
    cancel: &mut watch::Receiver<bool>,
) -> std::result::Result<IdentityInfo, AuthError> {
    tokio::select! {
        _ = cancel.changed() => Err(AuthError::cancelled("authentication was cancelled")),
        message = ui.recv() => match message {
            Ok(Some(UiMessage::SelectIdentity { id, uid })) if id == request.id => {
                let identity = request
                    .identities
                    .iter()
                    .find(|identity| identity.uid == uid && identity.kind == "unix-user")
                    .cloned()
                    .ok_or_else(|| {
                        AuthError::failed("the UI selected an identity that was not offered")
                    })?;
                Ok(identity)
            }
            Ok(Some(UiMessage::Cancel { .. })) | Ok(None) => {
                Err(AuthError::cancelled("authentication dialog was dismissed"))
            }
            Ok(Some(other)) => {
                Err(AuthError::failed(format!("unexpected UI message: {other:?}")))
            }
            Err(err) => Err(AuthError::failed(format!("UI protocol error: {err}"))),
        },
    }
}

async fn wait_for_response(
    ui: &mut UiProcess,
    request: &BeginRequest,
    cancel: &mut watch::Receiver<bool>,
) -> std::result::Result<Zeroizing<Vec<u8>>, AuthError> {
    tokio::select! {
        _ = cancel.changed() => Err(AuthError::cancelled("authentication was cancelled")),
        message = ui.recv() => match message {
            Ok(Some(UiMessage::Respond { id, value })) if id == request.id => {
                let bytes = BASE64
                    .decode(value.as_bytes())
                    .map_err(|err| AuthError::failed(format!("invalid base64 response: {err}")))?;
                Ok(Zeroizing::new(bytes))
            }
            Ok(Some(UiMessage::Cancel { .. })) | Ok(None) => {
                Err(AuthError::cancelled("authentication dialog was dismissed"))
            }
            Ok(Some(other)) => {
                Err(AuthError::failed(format!("unexpected UI message: {other:?}")))
            }
            Err(err) => Err(AuthError::failed(format!("UI protocol error: {err}"))),
        },
    }
}

fn done_message(id: &str, result: DoneResult, message: Option<String>) -> DaemonMessage {
    DaemonMessage::Done {
        id: id.to_owned(),
        result,
        message,
    }
}

fn auth_error_text(error: &AuthError) -> String {
    match error {
        AuthError::Cancelled(message) | AuthError::Failed(message) => message.clone(),
        AuthError::ZBus(error) => error.to_string(),
    }
}

fn max_attempts(inner: &Inner) -> u32 {
    inner.config.agent.max_attempts.max(1)
}

pub struct AgentInterface {
    handle: AgentHandle,
}

impl AgentInterface {
    pub fn new(handle: AgentHandle) -> Self {
        Self { handle }
    }
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl AgentInterface {
    async fn begin_authentication(
        &self,
        action_id: String,
        message: String,
        icon_name: String,
        details: HashMap<String, String>,
        cookie: String,
        identities: Vec<(String, HashMap<String, OwnedValue>)>,
    ) -> std::result::Result<(), AuthError> {
        let details: BTreeMap<String, String> = details.into_iter().collect();
        let identities = parse_identities(identities)?;
        let request = BeginRequest {
            id: String::new(),
            action_id,
            message,
            icon_name,
            details,
            cookie,
            identities,
        };
        self.handle.begin(request).await
    }

    async fn cancel_authentication(&self, cookie: String) -> std::result::Result<(), AuthError> {
        self.handle.cancel(&cookie).await;
        Ok(())
    }
}

fn parse_identities(
    identities: Vec<(String, HashMap<String, OwnedValue>)>,
) -> std::result::Result<Vec<IdentityInfo>, AuthError> {
    let mut parsed = Vec::new();
    for (kind, details) in identities {
        if kind != "unix-user" {
            continue;
        }
        let uid = details
            .get("uid")
            .and_then(|value| value.downcast_ref::<u32>().ok())
            .ok_or_else(|| AuthError::failed("identity is missing a valid uid"))?;
        parsed.push(IdentityInfo {
            kind,
            uid,
            username: session::username_for_uid(uid),
        });
    }
    if parsed.is_empty() {
        return Err(AuthError::failed("no supported identities were offered"));
    }
    Ok(parsed)
}
