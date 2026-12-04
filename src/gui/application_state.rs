use std::pin::Pin;
use std::sync::Arc;

use actor_macro::{active_model, with_executor};
use cxx_qt::CxxQtType;
use ractor::ActorRef;

use shoppinglist_core::mesh::application_state::ApplicationStateMsg;

use crate::actor::{ActorWiringModel, Actors};

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("sailfishos-shoppinglist/src/actor/registry.cxxqt.h");
        type ActorRegistry = crate::actor::ActorRegistry;
    }

    unsafe extern "RustQt" {
        #[qobject]
        #[qproperty(*mut ActorRegistry, registry, READ = get_registry, WRITE = set_registry)]
        #[qproperty(bool, ready, READ = get_ready, NOTIFY)]
        #[qproperty(bool, active, READ, WRITE = set_active, NOTIFY)]
        type ApplicationStateModel = super::ApplicationStateModelRust;

        fn get_registry(self: &ApplicationStateModel) -> *mut ActorRegistry;
        unsafe fn set_registry(self: Pin<&mut ApplicationStateModel>, registry: *mut ActorRegistry);
        fn get_ready(self: &ApplicationStateModel) -> bool;
        fn set_active(self: Pin<&mut ApplicationStateModel>, active: bool);
    }
}

pub use qobject::ApplicationStateModel;

/// Receives the application state from Qt and forwards it to the
/// application state actor.
#[active_model(qobject::ApplicationStateModel)]
pub struct ApplicationStateModelRust {
    active: bool,
    app_state: Option<ActorRef<ApplicationStateMsg>>,
}

impl Default for ApplicationStateModelRust {
    fn default() -> Self {
        Self {
            active: true,
            app_state: None,
            _active_model: Default::default(),
        }
    }
}

impl ApplicationStateModelRust {
    fn push(&self) {
        let Some(app_state) = &self.app_state else {
            return;
        };
        if let Err(err) = ractor::cast!(app_state, ApplicationStateMsg::SetIsActive(self.active)) {
            tracing::warn!("Could not send application state: {err:?}");
        }
    }
}

impl ApplicationStateModel {
    #[with_executor]
    fn set_active(mut self: Pin<&mut Self>, active: bool) {
        if self.active == active {
            return;
        }
        self.as_mut().rust_mut().active = active;
        self.push();
        self.active_changed();
    }
}

impl ActorWiringModel for ApplicationStateModel {
    fn connect_actors(mut self: Pin<&mut Self>, actors: Arc<Actors>) {
        self.as_mut().rust_mut().app_state = Some(actors.app_state.clone());
        // Qt may have set the state before the actors were available.
        self.push();
    }
}
