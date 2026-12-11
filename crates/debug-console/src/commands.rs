//! The console's commands: what exists, and the parts that talk to the actors.

use fracindex::Fracindex;
use n0_error::{Result, StackResultExt as _, anyerr};
use ractor::{ActorRef, call};
use shoppinglist_core::{
    actor::FlattenCall as _,
    link::parse_sharing_link,
    mesh::{
        shoppinglist::{ShoppingListMsg, store::ShoppingList},
        synced_state::SyncedStateMsg,
    },
    models::{
        ShoppingListId, ShoppingListItem, ShoppingListItemId, ShoppingListItemIndex,
        ShoppingListWithId,
    },
};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Usable from any view.
    Anywhere,
    /// Acts on the open shopping list.
    OpenList,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ArgKind {
    None,
    Text,
    List,
    OptionalList,
    Item,
    ItemThenText,
    Filter,
    Command,
}

pub struct Spec {
    pub name: &'static str,
    pub args: &'static str,
    pub about: &'static str,
    pub scope: Scope,
    pub arg: ArgKind,
}

impl Spec {
    pub fn usage(&self) -> String {
        if self.args.is_empty() {
            self.name.to_owned()
        } else {
            format!("{} {}", self.name, self.args)
        }
    }

    pub fn available(&self, list_open: bool) -> bool {
        list_open || self.scope == Scope::Anywhere
    }
}

#[rustfmt::skip]
pub const COMMANDS: &[Spec] = &[
    Spec { name: "open", args: "<list>", about: "open a shopping list", scope: Scope::Anywhere, arg: ArgKind::List },
    Spec { name: "close", args: "", about: "go back to the shopping lists", scope: Scope::OpenList, arg: ArgKind::None },
    Spec { name: "new", args: "<name>", about: "create a shopping list and open it", scope: Scope::Anywhere, arg: ArgKind::Text },
    Spec { name: "import", args: "<link>", about: "join a shared shopping list and open it", scope: Scope::Anywhere, arg: ArgKind::Text },
    Spec { name: "remove", args: "[list]", about: "forget (and delete) a shopping list, the open one by default", scope: Scope::Anywhere, arg: ArgKind::OptionalList },
    Spec { name: "add", args: "<item>", about: "add an item", scope: Scope::OpenList, arg: ArgKind::Text },
    Spec { name: "rename", args: "<n> <name>", about: "rename item n", scope: Scope::OpenList, arg: ArgKind::ItemThenText },
    Spec { name: "check", args: "<n>", about: "mark item n as completed", scope: Scope::OpenList, arg: ArgKind::Item },
    Spec { name: "uncheck", args: "<n>", about: "mark item n as not completed", scope: Scope::OpenList, arg: ArgKind::Item },
    Spec { name: "delete", args: "<n>", about: "delete item n", scope: Scope::OpenList, arg: ArgKind::Item },
    Spec { name: "clear-completed", args: "", about: "delete the completed items", scope: Scope::OpenList, arg: ArgKind::None },
    Spec { name: "title", args: "<name>", about: "rename the shopping list", scope: Scope::OpenList, arg: ArgKind::Text },
    Spec { name: "share", args: "", about: "print a share link", scope: Scope::OpenList, arg: ArgKind::None },
    Spec { name: "report", args: "", about: "show the debug report", scope: Scope::Anywhere, arg: ArgKind::None },
    Spec { name: "filter", args: "[directives]", about: "show or set the log filter (`filter reset` for the default)", scope: Scope::Anywhere, arg: ArgKind::Filter },
    Spec { name: "clear", args: "", about: "clear the log pane", scope: Scope::Anywhere, arg: ArgKind::None },
    Spec { name: "help", args: "[command]", about: "show the commands", scope: Scope::Anywhere, arg: ArgKind::Command },
    Spec { name: "quit", args: "", about: "stop", scope: Scope::Anywhere, arg: ArgKind::None },
];

pub fn spec(name: &str) -> Option<&'static Spec> {
    COMMANDS.iter().find(|spec| spec.name == name)
}

/// Items in the order they're shown (and numbered): incomplete items in list
/// order, then the completed ones, most recently completed first.
pub fn ordered_items(list: &ShoppingList) -> (Vec<&ShoppingListItem>, Vec<&ShoppingListItem>) {
    let (mut incomplete, mut completed): (Vec<_>, Vec<_>) = list
        .items
        .values()
        .partition(|item| item.completed_at.is_none());
    incomplete.sort_by_key(|item| item.incomplete_item_order_key());
    completed.sort_by_key(|item| item.completed_item_order_key());
    (incomplete, completed)
}

pub fn item_by_number(
    list: &ShoppingList,
    number: &str,
) -> std::result::Result<ShoppingListItemId, String> {
    let number: usize = number
        .parse()
        .map_err(|_| format!("{number:?} is not an item number"))?;
    let (incomplete, completed) = ordered_items(list);
    number
        .checked_sub(1)
        .and_then(|index| incomplete.iter().chain(&completed).nth(index))
        .map(|item| item.id)
        .ok_or_else(|| format!("The list has no item {number}"))
}

/// Finds a shopping list from its number, its name, or the start of its id.
pub fn find_list(
    lists: &[ShoppingListWithId],
    selector: &str,
) -> std::result::Result<ShoppingListId, String> {
    let selector = selector.trim();
    if selector.is_empty() {
        return Err("Which shopping list?".to_owned());
    }
    if let Ok(number) = selector.parse::<usize>() {
        return number
            .checked_sub(1)
            .and_then(|index| lists.get(index))
            .map(|list| list.id)
            .ok_or_else(|| format!("No shopping list has number {number}"));
    }
    let lower = selector.to_lowercase();
    let unique = |matches: Vec<&ShoppingListWithId>| match matches.as_slice() {
        [list] => Some(Ok(list.id)),
        [] => None,
        _ => Some(Err(format!(
            "More than one shopping list matches {selector:?}"
        ))),
    };
    let tries = [
        lists
            .iter()
            .filter(|l| l.inner.name.to_lowercase() == lower)
            .collect(),
        lists
            .iter()
            .filter(|l| l.id.to_string().starts_with(selector))
            .collect(),
        lists
            .iter()
            .filter(|l| l.inner.name.to_lowercase().starts_with(&lower))
            .collect(),
    ];
    tries
        .into_iter()
        .find_map(unique)
        .unwrap_or_else(|| Err(format!("No shopping list matches {selector:?}")))
}

/// Something that has to wait on the actors, so it runs off the UI loop.
pub enum Job {
    New(String),
    Import(String),
    Remove(ShoppingListId),
    Report,
    Add {
        list: ShoppingListId,
        item: ShoppingListItem,
    },
    RenameItem {
        list: ShoppingListId,
        id: ShoppingListItemId,
        name: String,
    },
    SetCompleted {
        list: ShoppingListId,
        id: ShoppingListItemId,
        completed: bool,
    },
    Delete {
        list: ShoppingListId,
        id: ShoppingListItemId,
    },
    ClearCompleted(ShoppingListId),
    Title {
        list: ShoppingListId,
        name: String,
    },
    Share(ShoppingListId),
}

pub enum Effect {
    None,
    Open(ShoppingListId),
    Removed(ShoppingListId),
}

pub struct Outcome {
    pub output: Vec<String>,
    pub effect: Effect,
    pub share_link: Option<String>,
}

impl Job {
    pub fn add(list: ShoppingListId, current: &ShoppingList, name: &str) -> Self {
        let (incomplete, _) = ordered_items(current);
        let index = match incomplete.last() {
            Some(last) => Fracindex::builder()
                .jitter()
                .after(&last.index.index())
                .build()
                .expect("Building fractional index failed, should be impossible"),
            None => Fracindex::default(),
        };
        Job::Add {
            list,
            item: ShoppingListItem {
                id: ShoppingListItemId::new(Uuid::new_v4()),
                index: ShoppingListItemIndex::new(index),
                name: name.to_owned(),
                created_at: chrono::Utc::now(),
                completed_at: None,
            },
        }
    }

    pub async fn run(self, synced_state: ActorRef<SyncedStateMsg>) -> Result<Outcome> {
        let done = |effect| {
            Ok(Outcome {
                output: Vec::new(),
                effect,
                share_link: None,
            })
        };
        match self {
            Job::New(name) => {
                let actor =
                    call!(synced_state, SyncedStateMsg::CreateShoppingList).flatten_call()?;
                let id = call!(actor, ShoppingListMsg::GetId).map_err(|err| anyerr!("{err}"))?;
                call!(synced_state, SyncedStateMsg::RenameShoppingList, id, name).flatten_call()?;
                Ok(Outcome {
                    output: vec![format!("created {id}")],
                    effect: Effect::Open(id),
                    share_link: None,
                })
            }
            Job::Import(link) => {
                let ticket = parse_sharing_link(&link)?;
                let id = ShoppingListId {
                    id: ticket.capability.id(),
                };
                call!(synced_state, |reply| SyncedStateMsg::OpenShoppingList {
                    id,
                    ticket: Some(ticket),
                    reply,
                })
                .flatten_call()?;
                Ok(Outcome {
                    output: vec![format!("joined {id}")],
                    effect: Effect::Open(id),
                    share_link: None,
                })
            }
            Job::Remove(id) => {
                call!(synced_state, SyncedStateMsg::RemoveShoppingList, id).flatten_call()?;
                Ok(Outcome {
                    output: vec![format!("removed {id}")],
                    effect: Effect::Removed(id),
                    share_link: None,
                })
            }
            Job::Report => {
                let report = call!(synced_state, SyncedStateMsg::GetDebugReport).flatten_call()?;
                Ok(Outcome {
                    output: format!("{report:#?}").lines().map(str::to_owned).collect(),
                    effect: Effect::None,
                    share_link: None,
                })
            }
            Job::Add { list, item } => {
                call!(
                    actor(&synced_state, list).await?,
                    ShoppingListMsg::AddItem,
                    item
                )
                .flatten_call()?;
                done(Effect::None)
            }
            Job::RenameItem { list, id, name } => {
                call!(actor(&synced_state, list).await?, |reply| {
                    ShoppingListMsg::UpdateItem { id, name, reply }
                })
                .flatten_call()?;
                done(Effect::None)
            }
            Job::SetCompleted {
                list,
                id,
                completed,
            } => {
                let completed_at = completed.then(chrono::Utc::now);
                call!(actor(&synced_state, list).await?, |reply| {
                    ShoppingListMsg::SetCompleted {
                        id,
                        completed_at,
                        reply,
                    }
                })
                .flatten_call()?;
                done(Effect::None)
            }
            Job::Delete { list, id } => {
                call!(
                    actor(&synced_state, list).await?,
                    ShoppingListMsg::DeleteItem,
                    id
                )
                .flatten_call()?;
                done(Effect::None)
            }
            Job::ClearCompleted(list) => {
                call!(
                    actor(&synced_state, list).await?,
                    ShoppingListMsg::ClearCompleted
                )
                .flatten_call()?;
                done(Effect::None)
            }
            Job::Title { list, name } => {
                call!(
                    actor(&synced_state, list).await?,
                    ShoppingListMsg::Rename,
                    name
                )
                .flatten_call()?;
                done(Effect::None)
            }
            Job::Share(list) => {
                let link = call!(actor(&synced_state, list).await?, ShoppingListMsg::Share)
                    .flatten_call()?;
                Ok(Outcome {
                    output: vec![link.clone(), "(copied to the clipboard, if the terminal allows it, and printed again on exit)".to_owned()],
                    effect: Effect::None,
                    share_link: Some(link),
                })
            }
        }
    }
}

/// The shopping list's actor, started again if it had stopped.
async fn actor(
    synced_state: &ActorRef<SyncedStateMsg>,
    id: ShoppingListId,
) -> Result<ActorRef<ShoppingListMsg>> {
    call!(synced_state, |reply| SyncedStateMsg::OpenShoppingList {
        id,
        ticket: None,
        reply,
    })
    .flatten_call()
    .context("Could not open the shopping list")
}

pub async fn fetch_lists(
    synced_state: ActorRef<SyncedStateMsg>,
) -> Result<Vec<ShoppingListWithId>> {
    call!(synced_state, SyncedStateMsg::ListShoppingLists).flatten_call()
}
