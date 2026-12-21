//! Who an API request comes from, as this node worked it out
//! (PROPOSALS-2026-12-I Part 2 §5.2). The API's auth middleware sets it
//! for the length of a request; code below it reads it with [`current`].
//!
//! T1 carries only the console, for the proxy rule. T2 adds the person
//! and records it on every write.

/// The caller of the request being served.
#[derive(Clone, Debug, Default)]
pub struct Caller {
    /// The console a request came from, over its link or with a token it
    /// was minted over that link. `None` for the node token and the CLI.
    pub console: Option<String>,
    /// The console belongs to this node's owner. Until certificates name
    /// people (Part 2 T4), every console this node serves is the owner's.
    pub owner: bool,
}

tokio::task_local! {
    static CALLER: Caller;
}

/// Run `f` as `caller`.
pub async fn scope<F: std::future::Future>(caller: Caller, f: F) -> F::Output {
    CALLER.scope(caller, f).await
}

/// The caller of the request being served, if this runs inside one.
pub fn current() -> Option<Caller> {
    CALLER.try_with(|c| c.clone()).ok()
}

/// Whether this node may forward the current request to a peer. A node
/// speaks only for its owner, so it forwards a console's request only when
/// the console is the owner's; anyone else's console connects to that node
/// itself, where its own person is checked (§5.2, Proxying).
pub fn may_forward() -> Result<(), String> {
    may_forward_as(current().as_ref())
}

fn may_forward_as(c: Option<&Caller>) -> Result<(), String> {
    match c {
        Some(Caller {
            console: Some(console),
            owner: false,
        }) => Err(format!(
            "this node forwards only its owner's requests; connect {console} to that node directly"
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_owners_console_is_forwarded() {
        assert!(may_forward_as(None).is_ok());
        let cli = Caller::default();
        assert!(may_forward_as(Some(&cli)).is_ok());
        let mine = Caller {
            console: Some("console-a".into()),
            owner: true,
        };
        assert!(may_forward_as(Some(&mine)).is_ok());
        let theirs = Caller {
            console: Some("console-b".into()),
            owner: false,
        };
        assert!(may_forward_as(Some(&theirs))
            .unwrap_err()
            .contains("directly"));
    }

    #[tokio::test]
    async fn the_scope_carries_the_caller() {
        assert!(current().is_none());
        let c = Caller {
            console: Some("console-x".into()),
            owner: false,
        };
        let seen = scope(c, async { current() }).await;
        assert_eq!(seen.unwrap().console.as_deref(), Some("console-x"));
        assert!(may_forward().is_ok());
    }
}
