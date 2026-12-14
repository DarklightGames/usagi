//! Levels' native data (`ULevelBase::Serialize` and `ULevel::Serialize` in
//! `Engine/Src/UnLevel.cpp`).

use crate::archive::{Archive, FString, Serialize};
use crate::{Error, ObjectRef, Result};

/// The first version whose levels don't start with a list of old reach
/// specs.
pub const LEVEL_MIN_VERSION: u16 = 98;

/// How many text blocks a level has (`NUM_LEVEL_TEXT_BLOCKS`).
pub const LEVEL_TEXT_BLOCKS: usize = 16;

/// An `FURL`: where a level was loaded from. Its fields are written in an
/// order of their own (`operator<<(FArchive&, FURL&)`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Url {
    pub protocol: FString,
    pub host: FString,
    pub map: FString,
    pub portal: FString,
    pub options: Vec<FString>,
    pub port: i32,
    pub valid: i32,
}
fields!(Url {
    protocol,
    host,
    map,
    portal,
    options,
    port,
    valid
});

/// A pair of `TravelInfo` (`TMap<FString,FString>`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TravelItem {
    pub key: FString,
    pub value: FString,
}
fields!(TravelItem { key, value });

/// `ULevel`'s native data, after its tagged properties: its actors, as
/// references, and where it came from. The actors and the level's model
/// are exports of the package.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Level {
    /// The actors, by their slot in the level; a deleted one is `None`.
    pub actors: Vec<ObjectRef>,
    /// The capacity the array was saved with (`ArrayMax`); the engine
    /// doesn't use it when it loads.
    pub actors_max: i32,
    pub url: Url,
    pub model: ObjectRef,
    /// The time it was saved at (`ApproxTime`).
    pub time: f32,
    pub first_deleted: ObjectRef,
    pub text_blocks: Vec<ObjectRef>,
    pub travel_info: Vec<TravelItem>,
}

impl Serialize for Level {
    fn serialize(&mut self, ar: &mut dyn Archive) -> Result<()> {
        if ar.version() < LEVEL_MIN_VERSION {
            return Err(Error::InvalidData {
                offset: ar.pos(),
                reason: format!(
                    "levels before version {} aren't read: they start with old reach specs",
                    LEVEL_MIN_VERSION
                ),
            });
        }
        // The actor list is its length twice (`ArrayNum` and `ArrayMax`),
        // then the actors, with no length of their own.
        let mut count = i32::try_from(self.actors.len()).expect("fewer than 2^31 actors");
        let at = ar.pos();
        ar.i32(&mut count, "level's actors")?;
        ar.i32(&mut self.actors_max, "level's actors")?;
        let count = usize::try_from(count).map_err(|_| Error::InvalidData {
            offset: at,
            reason: format!("the level has {} actors", count),
        })?;
        if ar.is_loading() {
            self.actors.clear();
            self.actors.resize_with(count, ObjectRef::default);
        }
        for actor in &mut self.actors {
            actor.serialize(ar)?;
        }
        self.url.serialize(ar)?;
        self.model.serialize(ar)?;
        ar.f32(&mut self.time, "level")?;
        self.first_deleted.serialize(ar)?;
        self.text_blocks.resize(LEVEL_TEXT_BLOCKS, ObjectRef::Null);
        for block in &mut self.text_blocks {
            block.serialize(ar)?;
        }
        self.travel_info.serialize(ar)
    }
}
