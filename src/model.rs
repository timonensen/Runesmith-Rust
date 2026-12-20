use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct GameData {
    pub champions: Vec<Champion>,
    pub trees: Vec<RuneTree>,
    pub shards: Vec<Rune>,
    pub items: Vec<GameItem>,
    pub synced_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Champion {
    pub id: i32,
    pub name: String,
    pub icon_path: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RuneTree {
    pub id: i32,
    pub name: String,
    pub icon_path: String,
    pub slots: Vec<Vec<Rune>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Rune {
    pub id: i32,
    pub name: String,
    pub icon_path: String,
    pub short_desc: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct GameItem {
    pub id: String,
    pub name: String,
    pub icon_path: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Top,
    Jungle,
    Middle,
    Bottom,
    Utility,
}

impl Role {
    pub const ALL: [Self; 5] = [
        Self::Top,
        Self::Jungle,
        Self::Middle,
        Self::Bottom,
        Self::Utility,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Top => "Top",
            Self::Jungle => "Jungle",
            Self::Middle => "Mid",
            Self::Bottom => "Bot",
            Self::Utility => "Support",
        }
    }

    pub fn from_lcu_position(position: &str) -> Option<Self> {
        match position.to_ascii_lowercase().as_str() {
            "top" => Some(Self::Top),
            "jungle" => Some(Self::Jungle),
            "middle" | "mid" => Some(Self::Middle),
            "bottom" | "bot" => Some(Self::Bottom),
            "utility" | "support" => Some(Self::Utility),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RunePage {
    pub id: String,
    pub name: String,
    pub champion_id: i32,
    #[serde(default)]
    pub roles: Vec<Role>,
    pub primary_tree_id: i32,
    pub secondary_tree_id: i32,
    pub primary_perks: Vec<i32>,
    pub secondary_perks: Vec<i32>,
    pub shard_perks: [i32; 3],
}

impl RunePage {
    pub fn is_ready(&self) -> bool {
        self.champion_id > 0
            && self.primary_tree_id > 0
            && self.secondary_tree_id > 0
            && self.primary_tree_id != self.secondary_tree_id
            && self.primary_perks.len() == 4
            && self.primary_perks.iter().all(|id| *id > 0)
            && self.secondary_perks.len() == 2
            && self.secondary_perks.iter().all(|id| *id > 0)
            && self.shard_perks.iter().all(|id| *id > 0)
    }

    pub fn selected_perk_ids(&self) -> Vec<i32> {
        self.primary_perks
            .iter()
            .chain(self.secondary_perks.iter())
            .copied()
            .chain(self.shard_perks)
            .collect()
    }
}

impl GameData {
    pub fn supports_page(&self, page: &RunePage) -> bool {
        if !page.is_ready()
            || !self
                .champions
                .iter()
                .any(|champion| champion.id == page.champion_id)
        {
            return false;
        }
        let Some(primary) = self
            .trees
            .iter()
            .find(|tree| tree.id == page.primary_tree_id)
        else {
            return false;
        };
        let Some(secondary) = self
            .trees
            .iter()
            .find(|tree| tree.id == page.secondary_tree_id)
        else {
            return false;
        };
        if page.primary_perks.iter().enumerate().any(|(index, id)| {
            !primary
                .slots
                .get(index)
                .is_some_and(|slot| slot.iter().any(|rune| rune.id == *id))
        }) {
            return false;
        }

        let selected_secondary_slots = page
            .secondary_perks
            .iter()
            .map(|id| {
                secondary
                    .slots
                    .iter()
                    .enumerate()
                    .skip(1)
                    .take(3)
                    .find(|(_, slot)| slot.iter().any(|rune| rune.id == *id))
                    .map(|(index, _)| index)
            })
            .collect::<Vec<_>>();
        if selected_secondary_slots.len() != 2
            || selected_secondary_slots[0].is_none()
            || selected_secondary_slots[1].is_none()
            || selected_secondary_slots[0] == selected_secondary_slots[1]
        {
            return false;
        }

        let shard_groups: [&[i32]; 3] = [
            &[5005, 5007, 5008],
            &[5002, 5003, 5008, 5010],
            &[5001, 5011, 5013],
        ];
        page.shard_perks.iter().enumerate().all(|(index, id)| {
            shard_groups[index].contains(id) && self.shards.iter().any(|shard| shard.id == *id)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_requires_two_secondary_slots_and_three_supported_shards() {
        let rune = |id| Rune {
            id,
            name: format!("Rune {id}"),
            icon_path: String::new(),
            short_desc: String::new(),
        };
        let data = GameData {
            champions: vec![Champion {
                id: 1,
                name: "Test".into(),
                icon_path: String::new(),
            }],
            trees: vec![
                RuneTree {
                    id: 8000,
                    name: "Primary".into(),
                    icon_path: String::new(),
                    slots: vec![vec![rune(1)], vec![rune(2)], vec![rune(3)], vec![rune(4)]],
                },
                RuneTree {
                    id: 8100,
                    name: "Secondary".into(),
                    icon_path: String::new(),
                    slots: vec![
                        vec![rune(10)],
                        vec![rune(11)],
                        vec![rune(12)],
                        vec![rune(13)],
                        vec![rune(5005)],
                        vec![rune(5002)],
                        vec![rune(5001)],
                    ],
                },
            ],
            shards: vec![rune(5005), rune(5002), rune(5001)],
            ..Default::default()
        };
        let page = RunePage {
            id: "page".into(),
            name: "Test page".into(),
            champion_id: 1,
            roles: vec![],
            primary_tree_id: 8000,
            secondary_tree_id: 8100,
            primary_perks: vec![1, 2, 3, 4],
            secondary_perks: vec![11, 12],
            shard_perks: [5005, 5002, 5001],
        };
        assert!(data.supports_page(&page));

        let mut invalid = page.clone();
        invalid.secondary_perks = vec![11, 11];
        assert!(!data.supports_page(&invalid));

        invalid.secondary_perks = vec![5005, 11];
        assert!(!data.supports_page(&invalid));
    }

    #[test]
    fn older_saved_pages_default_to_no_role_restrictions() {
        let page: RunePage = serde_json::from_value(serde_json::json!({
            "id": "page",
            "name": "Test page",
            "champion_id": 1,
            "primary_tree_id": 8000,
            "secondary_tree_id": 8100,
            "primary_perks": [1, 2, 3, 4],
            "secondary_perks": [11, 12],
            "shard_perks": [5005, 5002, 5001]
        }))
        .expect("deserialize page without roles");
        assert!(page.roles.is_empty());
    }
}
