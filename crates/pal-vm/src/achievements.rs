//! Host contract for achievement requests. No script profile emits them yet.

use std::sync::Arc;

/// An achievement operation scoped to the game session that emitted it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AchievementRequest<'a> {
    Unlock(&'a str),
    ResetAll,
}

/// Handles requests synchronously on the game thread. The host owns persistence
/// and platform integration. The identifier is borrowed only for the call.
pub type AchievementHandler = Arc<dyn Fn(AchievementRequest<'_>) + Send + Sync>;
