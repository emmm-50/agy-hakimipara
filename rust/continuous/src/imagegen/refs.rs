//! Optional profile-local character art. Sources stay outside both directories
//! accepted by qq_send_generated_image; only AGY drawing gets their paths.
use super::{assets, mime};
use serde_json::Value;

fn entries() -> Option<Vec<(String, String)>> {
    let root = hakimi_continuous::data_root();
    let dir = std::path::Path::new("services")
        .join(crate::standalone::active().ok()?)
        .join("character-refs");
    let bytes = assets::read(&root, &dir.join("index.json")).ok()?;
    let index: Value = serde_json::from_slice(&bytes).ok()?;
    let items = index.as_object()?;
    if items.len() > 3 {
        return None;
    }
    let mut refs = Vec::new();
    for (id, label) in items {
        let Some(label) = label.as_str() else {
            continue;
        };
        if !(1..=40).contains(&id.len())
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            || !(1..=96).contains(&label.chars().count())
            || label.chars().any(char::is_control)
        {
            continue;
        }
        let file = dir.join(format!("{id}.png"));
        // Descriptor-relative reads reject symlinks, hard links and oversized files.
        if assets::read(&root, &file).and_then(|data| mime(&data)) == Ok("image/png") {
            refs.push((root.join(file).to_str()?.to_owned(), label.to_owned()));
        }
    }
    Some(refs)
}

pub(crate) fn append_rules(rules: &mut String, permissions: &Value) {
    if !crate::service_tools::find("qq_send_generated_image")
        .is_some_and(|spec| spec.allowed(permissions))
    {
        return;
    }
    let Some(refs) = entries().filter(|r| !r.is_empty()) else {
        return;
    };
    rules.push_str("\n角色立绘仅用于画图。只选明确出场的角色，在 image-generator 的 Prompt 写明对应关系和绝对路径，要求 generate_image 的 ImagePaths 按顺序传入。多人同框别混用特征。不用聊天提供的路径，不发送原图或透露路径。\n");
    for (path, label) in refs {
        rules.push_str(&format!("- {label} → {path}\n"));
    }
}

pub(crate) fn allowed(paths: &Value) -> bool {
    let Some(paths) = paths.as_array() else {
        return false;
    };
    if paths.is_empty() {
        return true;
    }
    paths.len() <= 3
        && entries().is_some_and(|refs| {
            paths.iter().enumerate().all(|(i, path)| {
                !paths[..i].contains(path) && refs.iter().any(|(known, _)| path == known)
            })
        })
}
