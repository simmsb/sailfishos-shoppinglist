use ractor::{ActorProcessingErr, ActorRef};

use crate::actor::{ActorStats, HasStats, ShouldMeasureMessage};

pub struct ApplicationStateActor;

pub struct ApplicationStateArgs {
    pub is_active: bool,
}

pub struct ApplicationState {
    is_active: bool,
    stats: ActorStats,
}

impl HasStats for ApplicationState {
    fn stats_mut(&mut self) -> &mut ActorStats {
        &mut self.stats
    }
}

impl ShouldMeasureMessage for ApplicationStateMsg {
    fn should_measure(&self) -> bool {
        true
    }
}

#[ractor::actor(
    message = pub enum ApplicationStateMsg,
    state = ApplicationState,
    arguments = ApplicationStateArgs,
)]
impl ApplicationStateActor {
    async fn pre_start(
        &self,
        _myself: ActorRef<ApplicationStateMsg>,
        args: ApplicationStateArgs,
    ) -> Result<ApplicationState, ActorProcessingErr> {
        Ok(ApplicationState {
            is_active: args.is_active,
            stats: ActorStats::new("application-state"),
        })
    }

    #[ractor::message(SetIsActive(is_active))]
    fn set_is_active(&self, is_active: bool, state: &mut ApplicationState) {
        if state.is_active != is_active {
            tracing::debug!(is_active, "Application state changed");
        }
        state.is_active = is_active;
    }

    #[ractor::rpc(GetIsActive(reply))]
    fn get_is_active(&self, state: &ApplicationState) -> bool {
        state.is_active
    }
}
