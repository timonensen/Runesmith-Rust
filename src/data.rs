use std::collections::{BTreeSet, HashSet};

use serde_json::Value;

use crate::model::{Champion, GameData, GameItem, Rune, RuneTree};

pub fn parse_game_data(
    champions_json: Value,
    styles_json: Value,
    perks_json: Value,
    items_json: Value,
) -> GameData {
    let champions = array_at(&champions_json, &["champions"])
        .or_else(|| champions_json.as_array())
        .into_iter()
        .flatten()
        .filter_map(parse_champion)
        .collect();
    let champions = deduplicate_champions(champions);

    let perks = array_at(&perks_json, &["perks"]).or_else(|| perks_json.as_array());
    let mut trees = array_at(&styles_json, &["styles", "perkStyles", "perkstyles"])
        .or_else(|| styles_json.as_array())
        .into_iter()
        .flatten()
        .filter_map(|style| parse_tree(style, perks))
        .collect::<Vec<_>>();
    trees.sort_by(|left, right| left.name.cmp(&right.name));

    let shards = perks
        .into_iter()
        .flatten()
        .filter_map(parse_shard)
        .collect();

    let items = collect_items(&items_json);
    GameData {
        champions,
        trees,
        shards,
        items,
        synced_at: Some(format!("{:?}", std::time::SystemTime::now())),
    }
}

pub fn deduplicate_champions(mut champions: Vec<Champion>) -> Vec<Champion> {
    champions.sort_by_key(|champion| champion.id);
    let mut names = HashSet::with_capacity(champions.len());
    champions.retain(|champion| names.insert(champion.name.to_lowercase()));
    champions
}

pub fn asset_paths(data: &GameData) -> Vec<String> {
    let mut paths = BTreeSet::new();
    for path in data
        .champions
        .iter()
        .map(|item| item.icon_path.as_str())
        .chain(data.trees.iter().map(|tree| tree.icon_path.as_str()))
        .chain(data.trees.iter().flat_map(|tree| {
            tree.slots
                .iter()
                .flatten()
                .map(|rune| rune.icon_path.as_str())
        }))
        .chain(data.shards.iter().map(|rune| rune.icon_path.as_str()))
        .chain(data.items.iter().map(|item| item.icon_path.as_str()))
    {
        if !path.is_empty() {
            paths.insert(path.to_owned());
        }
    }
    paths.into_iter().collect()
}

fn array_at<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Vec<Value>> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_array))
}

fn parse_champion(value: &Value) -> Option<Champion> {
    let id = integer(value.get("id")?)?;
    if id <= 0 {
        return None;
    }

    Some(Champion {
        id,
        name: text(value.get("name")?)?,
        icon_path: text(
            value
                .get("squarePortraitPath")
                .or_else(|| value.get("iconPath"))?,
        )?,
    })
}

fn parse_tree(value: &Value, perks: Option<&Vec<Value>>) -> Option<RuneTree> {
    let id = integer(value.get("id")?)?;
    let mut slots = Vec::new();
    if let Some(raw_slots) = value.get("slots").and_then(Value::as_array) {
        for raw_slot in raw_slots.iter().take(4) {
            let raw_runes = raw_slot
                .get("runes")
                .or_else(|| raw_slot.get("perks"))
                .and_then(Value::as_array);
            let parsed = raw_runes
                .into_iter()
                .flatten()
                .filter_map(|rune| parse_rune(rune, perks))
                .collect::<Vec<_>>();
            if !parsed.is_empty() {
                slots.push(parsed);
            }
        }
    }
    if slots.is_empty() {
        return None;
    }
    Some(RuneTree {
        id,
        name: text(value.get("name")?)?,
        icon_path: text(value.get("iconPath").or_else(|| value.get("icon"))?)?,
        slots,
    })
}

fn parse_rune(value: &Value, perks: Option<&Vec<Value>>) -> Option<Rune> {
    let id = value
        .get("id")
        .and_then(integer)
        .or_else(|| integer(value))?;
    if let Some(perks) = perks {
        if let Some(full) = perks
            .iter()
            .find(|perk| perk.get("id").and_then(integer) == Some(id))
        {
            return Some(Rune {
                id,
                name: text(full.get("name")?)?,
                icon_path: text(full.get("iconPath").or_else(|| full.get("icon"))?)?,
                short_desc: optional_text(
                    full.get("shortDesc")
                        .or_else(|| full.get("shortDescription")),
                ),
            });
        }
    }
    Some(Rune {
        id,
        name: text(value.get("name")?)?,
        icon_path: text(value.get("iconPath").or_else(|| value.get("icon"))?)?,
        short_desc: optional_text(
            value
                .get("shortDesc")
                .or_else(|| value.get("shortDescription")),
        ),
    })
}

fn parse_shard(value: &Value) -> Option<Rune> {
    let id = integer(value.get("id")?)?;
    if !(5000..6000).contains(&id) {
        return None;
    }
    Some(Rune {
        id,
        name: text(value.get("name")?)?,
        icon_path: text(value.get("iconPath").or_else(|| value.get("icon"))?)?,
        short_desc: optional_text(
            value
                .get("shortDesc")
                .or_else(|| value.get("shortDescription")),
        ),
    })
}

fn collect_items(value: &Value) -> Vec<GameItem> {
    let mut result = Vec::new();
    collect_item_values(value, &mut result);
    result
}

fn collect_item_values(value: &Value, result: &mut Vec<GameItem>) {
    match value {
        Value::Array(values) => {
            for value in values {
                collect_item_values(value, result);
            }
        }
        Value::Object(map) => {
            if let (Some(name), Some(icon_path)) = (
                value.get("name").and_then(Value::as_str),
                value
                    .get("iconPath")
                    .or_else(|| value.get("icon"))
                    .and_then(Value::as_str),
            ) {
                result.push(GameItem {
                    id: value
                        .get("id")
                        .and_then(Value::as_i64)
                        .map(|id| id.to_string())
                        .unwrap_or_default(),
                    name: name.to_owned(),
                    icon_path: icon_path.to_owned(),
                });
            }
            for child in map.values() {
                collect_item_values(child, result);
            }
        }
        _ => {}
    }
}

fn integer(value: &Value) -> Option<i32> {
    value
        .as_i64()
        .and_then(|id| i32::try_from(id).ok())
        .or_else(|| value.as_str().and_then(|id| id.parse().ok()))
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(ToOwned::to_owned)
}

fn optional_text(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lcu_trees_and_stat_shards() {
        let champions = serde_json::json!([
            {
                "id": -1,
                "name": "None",
                "squarePortraitPath": "/lol-game-data/assets/v1/champion-icons/-1.png"
            },
            {
                "id": 1,
                "name": "Annie",
                "squarePortraitPath": "/lol-game-data/assets/v1/champion-icons/1.png"
            },
            {
                "id": 60001,
                "name": "Annie",
                "squarePortraitPath": "/lol-game-data/assets/v1/champion-icons/60001.png"
            }
        ]);
        let styles = serde_json::json!({
            "schemaVersion": 1,
            "styles": [{
                "id": 8400,
                "name": "Resolve",
                "iconPath": "/lol-game-data/assets/v1/perk-images/Styles/7204_Resolve.png",
                "slots": [
                    {"type": "kKeyStone", "perks": [8005]},
                    {"type": "kOffensive", "perks": [8006]},
                    {"type": "kFlex", "perks": [8007]},
                    {"type": "kDefense", "perks": [8008]},
                    {"type": "kOffense", "perks": [5005, 5008, 5007]},
                    {"type": "kFlex", "perks": [5002, 5003, 5008]},
                    {"type": "kDefense", "perks": [5001, 5011, 5013]}
                ]
            }]
        });
        let perks = serde_json::json!([
            {"id": 8005, "name": "Press the Attack", "iconPath": "/rune.png"},
            {"id": 8006, "name": "Rune 2", "iconPath": "/rune2.png"},
            {"id": 8007, "name": "Rune 3", "iconPath": "/rune3.png"},
            {"id": 8008, "name": "Rune 4", "iconPath": "/rune4.png"},
            {"id": 5008, "name": "Adaptive Force", "iconPath": "/shard.png"},
            {"id": 5005, "name": "Attack Speed", "iconPath": "/shard2.png"},
            {"id": 5002, "name": "Armor", "iconPath": "/shard3.png"},
            {"id": 5001, "name": "Health", "iconPath": "/shard4.png"}
        ]);
        let data = parse_game_data(champions, styles, perks, serde_json::json!([]));

        assert_eq!(data.champions.len(), 1);
        assert_eq!(data.champions[0].name, "Annie");
        assert_eq!(data.champions[0].id, 1);
        assert_eq!(data.trees[0].name, "Resolve");
        assert_eq!(data.trees[0].slots.len(), 4);
        assert_eq!(data.trees[0].slots[0][0].id, 8005);
        assert!(data.trees[0]
            .slots
            .iter()
            .flatten()
            .all(|rune| !(5000..6000).contains(&rune.id)));
        assert_eq!(data.shards[0].id, 5008);
    }

    #[test]
    fn deduplicates_champion_variants_and_keeps_the_lowest_id() {
        let champions = vec![
            Champion {
                id: 60001,
                name: "Annie".into(),
                icon_path: "/variant.png".into(),
            },
            Champion {
                id: 2,
                name: "Olaf".into(),
                icon_path: "/olaf.png".into(),
            },
            Champion {
                id: 1,
                name: "ANNIE".into(),
                icon_path: "/annie.png".into(),
            },
        ];

        let deduplicated = deduplicate_champions(champions);
        assert_eq!(deduplicated.len(), 2);
        assert_eq!(deduplicated[0].id, 1);
        assert_eq!(deduplicated[0].icon_path, "/annie.png");
        assert_eq!(deduplicated[1].id, 2);
    }
}
