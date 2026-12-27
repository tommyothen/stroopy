//! Notices when the microphone being recorded from is muted.
//!
//! Only runs while recording. PipeWire says when anything changes, so nothing
//! polls, and recording never waits for it. It only looks, and never unmutes.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::{collections::HashMap, process::Stdio};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    sync::mpsc,
    task::JoinHandle,
};

/// Put on our recording's node, as another program could share its name.
pub const TAG: &str = "stroopy.recording";

pub struct Mute {
    /// Says true when it's muted, then false when it isn't.
    pub changes: mpsc::UnboundedReceiver<bool>,
    task: JoinHandle<()>,
}

impl Mute {
    /// `tag` is what the recording's node has for `TAG`.
    pub fn watch(tag: String) -> Self {
        let (tell, changes) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            if let Err(error) = follow(&tag, &tell).await {
                tracing::warn!("can't tell if the microphone is muted: {error:#}");
            }
        });
        Self { changes, task }
    }
}

impl Drop for Mute {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn follow(tag: &str, tell: &mpsc::UnboundedSender<bool>) -> Result<()> {
    let mut process = Command::new("pw-dump")
        .arg("--monitor")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("pw-dump")?;
    let stdout = process.stdout.take().context("pw-dump has no output")?;
    let mut lines = BufReader::new(stdout).lines();
    let mut graph = Graph::default();
    let mut muted = false;
    // One array of everything, then one for each change.
    let mut array = String::new();
    while let Some(line) = lines.next_line().await? {
        array.push_str(&line);
        if line != "]" {
            continue;
        }
        graph.update(serde_json::from_str(&array)?);
        array.clear();
        let now = graph.is_muted(tag);
        if std::mem::replace(&mut muted, now) != now && tell.send(now).is_err() {
            break;
        }
    }
    Ok(())
}

/// The parts of PipeWire's graph that say where a recording comes from.
#[derive(Default)]
struct Graph {
    nodes: HashMap<u32, Node>,
    /// From which node, to which node.
    links: HashMap<u32, (u32, u32)>,
}

#[derive(Default)]
struct Node {
    tag: Option<String>,
    /// Recording what's playing has nothing to do with a microphone.
    speaker: bool,
    silenced: bool,
}

#[derive(Deserialize)]
struct Object {
    id: u32,
    #[serde(rename = "type", default)]
    kind: String,
    /// None once it's gone.
    info: Option<Info>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "kebab-case", default)]
struct Info {
    props: HashMap<String, serde_json::Value>,
    params: Params,
    output_node_id: Option<u32>,
    input_node_id: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Params {
    #[serde(rename = "Props")]
    props: Vec<Volume>,
}

#[derive(Deserialize)]
struct Volume {
    mute: Option<bool>,
    #[serde(rename = "channelVolumes", default)]
    channels: Vec<f32>,
}

impl Graph {
    fn update(&mut self, objects: Vec<Object>) {
        for Object { id, kind, info } in objects {
            let Some(info) = info else {
                self.nodes.remove(&id);
                self.links.remove(&id);
                continue;
            };
            if let (Some(from), Some(to)) = (info.output_node_id, info.input_node_id) {
                self.links.insert(id, (from, to));
            } else if kind == "PipeWire:Interface:Node" {
                let node = self.nodes.entry(id).or_default();
                let text = |key| Some(info.props.get(key)?.as_str()?.to_owned());
                node.tag = text(TAG).or(node.tag.take());
                node.speaker |= text("media.class").is_some_and(|class| class == "Audio/Sink");
                if let Some(volume) = info.params.props.iter().find(|v| v.mute.is_some()) {
                    let down = |channel: &f32| *channel <= 0.0;
                    let zero = !volume.channels.is_empty() && volume.channels.iter().all(down);
                    node.silenced = volume.mute == Some(true) || zero;
                }
            }
        }
    }

    /// False if it isn't recording from anything, as that's another problem.
    fn is_muted(&self, tag: &str) -> bool {
        let ours = |node: &&Node| node.tag.as_deref() == Some(tag);
        let mut sources = self.links.values().filter_map(|(from, to)| {
            self.nodes.get(to).filter(ours)?;
            self.nodes.get(from)
        });
        let muted = |node: &Node| node.silenced && !node.speaker;
        sources.next().is_some_and(muted) && sources.all(muted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_microphone_in_use_counts() {
        let node = |id: u32, props: serde_json::Value, mute: bool, volume: f32| {
            json!({ "id": id, "type": "PipeWire:Interface:Node", "info": { "props": props,
                "params": { "Props": [{ "mute": mute, "channelVolumes": [volume, volume] }] } } })
        };
        let microphone = |id, mute, volume| node(id, json!({"node.id": id}), mute, volume);
        let link = |from: u32| {
            json!({ "id": 9, "type": "PipeWire:Interface:Link",
                "info": { "output-node-id": from, "input-node-id": 1 } })
        };
        let gone = |id: u32| json!({ "id": id, "info": null });
        let mut graph = Graph::default();
        let mut after = |objects: Vec<serde_json::Value>| {
            graph.update(serde_json::from_value(json!(objects)).unwrap());
            graph.is_muted("7")
        };
        let ours = node(1, json!({ TAG: "7" }), false, 1.0);
        // Another microphone is muted, and ours isn't connected yet.
        assert!(!after(vec![ours, microphone(2, true, 1.0)]));
        assert!(!after(vec![microphone(3, false, 0.5), link(3)]));
        assert!(after(vec![microphone(3, true, 0.5)]));
        assert!(!after(vec![microphone(3, false, 0.5)]));
        assert!(after(vec![microphone(3, false, 0.0)]));
        // Unplugged isn't muted, and the next one is judged on its own.
        assert!(!after(vec![gone(9), gone(3)]));
        assert!(after(vec![link(2)]));
    }
}
