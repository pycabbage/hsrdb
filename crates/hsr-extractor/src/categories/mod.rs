//! All 16 semantic extraction categories (`02-output-format-and-taxonomy.md` §2 & §5).

pub mod books;
pub mod characters;
pub mod conversations;
pub mod currency_wars;
pub mod cutscenes;
pub mod enemies;
pub mod events;
pub mod fate_collab;
pub mod items;
pub mod light_cones;
pub mod messages;
pub mod relics;
pub mod simulated_universe;
pub mod stories;
pub mod system_and_ui;
pub mod world;

use crate::context::LangContext;
use crate::error::ExtractError;
use crate::model::{Category, Document};

/// Dispatches structured extraction for a single [`Category`].
pub fn extract_category(
    category: Category,
    ctx: &LangContext<'_>,
) -> Result<Vec<Document>, ExtractError> {
    match category {
        Category::Stories => stories::extract(ctx),
        Category::Conversations => conversations::extract(ctx),
        Category::Cutscenes => cutscenes::extract(ctx),
        Category::Books => books::extract(ctx),
        Category::Messages => messages::extract(ctx),
        Category::Characters => characters::extract(ctx),
        Category::LightCones => light_cones::extract(ctx),
        Category::Relics => relics::extract(ctx),
        Category::SimulatedUniverse => simulated_universe::extract(ctx),
        Category::CurrencyWars => currency_wars::extract(ctx),
        Category::FateCollab => fate_collab::extract(ctx),
        Category::Enemies => enemies::extract(ctx),
        Category::Items => items::extract(ctx),
        Category::World => world::extract(ctx),
        Category::Events => events::extract(ctx),
        Category::SystemAndUi => system_and_ui::extract(ctx),
    }
}
