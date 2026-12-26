use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};

use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::Remote;

/// 预留 gzip 和 GitHub Base64 包装空间，避免超过 Contents 的读取上限。
const BLOCK_SIZE: usize = 512 * 1024;
/// 限制单次还原的总数据量，防止异常清单反复引用同一压缩块。
const MAX_BYTES: usize = 256 * 1024 * 1024;
/// 高频变化的会话和配置保存在主体，独立保存大字段，便于复用词本和旧日志。
const COLUMNS: [&str; 3] = ["words", "logs", "progress"];
/// 最后提交的清单是唯一可变的云端文件。
const MANIFEST: &str = "manifest.json";

/// 按原始字节的摘要缓存，压缩器升级不会改变数据身份。
pub(super) type Blocks = BTreeMap<String, Vec<u8>>;

/// 只允许使用本版本可以完整理解的清单。
#[derive(Serialize, Deserialize, PartialEq, Debug)]
pub(super) struct Manifest {
    /// 数据布局和合并规则的兼容版本。
    format: u32,
    /// 去除大字段后，按原顺序分块的学习快照。
    body: Vec<String>,
    /// 每个任务按固定列序保存词本、日志和卡片。
    tables: Vec<[Vec<String>; 3]>,
}

/// 本次读取的清单及其条件写版本，首次创建时两者都为空。
pub(super) struct Head {
    /// 已完整发布的版本。
    current: Option<Manifest>,
    /// HTTP 服务的文件版本。Git 由传输层保管整个分支的版本。
    tag: Option<String>,
}

/// 每块独立校验，重试时可以安全复用上次已传成功的内容。
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// 云端与本地恢复点使用相同的无损压缩格式。
pub(super) fn compress(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    gzip.write_all(bytes)
        .and_then(|_| gzip.finish())
        .map_err(|e| e.to_string())
}

/// 只接受指定大小内的压缩内容。
fn decompress(bytes: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let mut raw = Vec::new();
    GzDecoder::new(bytes)
        .take(limit as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|_| "同步数据解压失败")?;
    if raw.len() > limit {
        return Err("同步数据过大，请检查词本和历史记录".into());
    }
    Ok(raw)
}

/// 解压并解析本地恢复点，提交时统一校验业务字段。
pub(super) fn restore(bytes: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(&decompress(bytes, MAX_BYTES)?).map_err(|_| "恢复点数据损坏".into())
}

impl Manifest {
    /// 从已校验的学习数据提取分块，避免在每个任务里重复上传相同的词本。
    pub(super) fn pack(mut snapshot: Value, blocks: &mut Blocks) -> Result<Self, String> {
        let mut total = 0;
        let mut split = |value: &Value| -> Result<Vec<String>, String> {
            let raw = serde_json::to_vec(value).map_err(|e| e.to_string())?;
            total += raw.len();
            if total > MAX_BYTES {
                return Err("本次学习数据超过同步容量限制".into());
            }
            Ok(raw
                .chunks(BLOCK_SIZE)
                .map(|chunk| {
                    let id = digest(chunk);
                    blocks.entry(id.clone()).or_insert_with(|| chunk.to_vec());
                    id
                })
                .collect())
        };
        let mut tables = Vec::new();
        for task in snapshot["tasks"].as_array_mut().ok_or("缺少学习任务")? {
            let mut columns: [Vec<String>; 3] = Default::default();
            for (slot, key) in std::iter::zip(&mut columns, COLUMNS) {
                *slot = split(&task[key].take())?;
            }
            tables.push(columns);
        }
        Ok(Self {
            format: 1,
            body: split(&snapshot)?,
            tables,
        })
    }

    /// 先检查清单大小，避免上传完数据后才发现无法发布。
    fn encode(&self) -> Result<Vec<u8>, String> {
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        if bytes.len() > BLOCK_SIZE {
            return Err("任务过多，云端清单超过容量限制".into());
        }
        Ok(bytes)
    }

    /// 清单中的摘要只用于定位本次版本引用的块。
    fn ids(&self) -> impl Iterator<Item = &String> {
        self.body
            .iter()
            .chain(self.tables.iter().flatten().flatten())
    }

    /// 按清单的列序恢复完整学习数据，禁止缺列或错位。
    fn unpack(&self, blocks: &Blocks) -> Result<Value, String> {
        let mut remaining = MAX_BYTES;
        let mut join = |ids: &[String]| -> Result<Value, String> {
            let mut raw = Vec::new();
            for id in ids {
                let chunk = blocks.get(id).ok_or("云端缺少同步数据块")?;
                remaining = remaining.checked_sub(chunk.len()).ok_or("同步数据过大")?;
                raw.extend_from_slice(chunk);
            }
            serde_json::from_slice(&raw).map_err(|_| "同步数据格式异常".into())
        };
        let mut snapshot = join(&self.body)?;
        let tasks = snapshot
            .get_mut("tasks")
            .and_then(Value::as_array_mut)
            .ok_or("云端任务列表异常")?;
        if tasks.len() != self.tables.len() {
            return Err("云端任务数量不一致".into());
        }
        for (task, columns) in tasks.iter_mut().zip(&self.tables) {
            let fields = task.as_object_mut().ok_or("云端任务格式异常")?;
            for (key, ids) in COLUMNS.iter().zip(columns) {
                fields.insert(key.to_string(), join(ids)?);
            }
        }
        Ok(snapshot)
    }
}

impl Head {
    /// 以规范化清单的摘要判断数据有无变化，独立于各服务返回的版本号。
    pub(super) fn fingerprint(&self) -> Result<Option<String>, String> {
        self.current
            .as_ref()
            .map(|manifest| manifest.encode().map(|bytes| digest(&bytes)))
            .transpose()
    }

    /// 仅首次同步允许缺少清单，已同步的设备由调用者检查异常删除。
    pub(super) async fn read(remote: &Remote) -> Result<Self, String> {
        let Some((bytes, tag)) = remote.get(MANIFEST).await? else {
            return Ok(Self {
                current: None,
                tag: None,
            });
        };
        let manifest: Manifest = serde_json::from_slice(&bytes)
            .map_err(|_| "云端清单格式错误，请检查同步目录或升级拾词")?;
        if manifest.format != 1 {
            return Err("云端格式不兼容，请升级拾词".into());
        }
        if bytes.len() > BLOCK_SIZE
            || manifest
                .ids()
                .any(|id| id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("云端清单包含无效数据块".into());
        }
        Ok(Self {
            current: Some(manifest),
            tag: Some(tag),
        })
    }

    /// 用上次同步的本地基线重建已有块，只下载本机缺少的内容。
    pub(super) async fn download(&self, remote: &Remote, base: &Value) -> Result<Value, String> {
        let Some(current) = &self.current else {
            if !base.is_null() {
                return Err("云端清单丢失，请检查同步目录后重试".into());
            }
            return Ok(Value::Null);
        };
        let mut blocks = Blocks::new();
        if !base.is_null() && Manifest::pack(base.clone(), &mut blocks)? == *current {
            return Ok(base.clone());
        }
        let mut remaining = MAX_BYTES;
        for id in current.ids() {
            if !blocks.contains_key(id) {
                let (bytes, _) = remote
                    .get(&format!("{id}.gz"))
                    .await?
                    .ok_or("云端同步数据不完整")?;
                let raw = decompress(&bytes, BLOCK_SIZE)?;
                if digest(&raw) != *id {
                    return Err("云端同步数据校验失败".into());
                }
                blocks.insert(id.clone(), raw);
            }
            remaining = remaining
                .checked_sub(blocks[id].len())
                .ok_or("同步数据过大")?;
        }
        current.unpack(&blocks)
    }

    /// 数据块不可变，上传中断可以重用它们。仅清单更新需要争用同一个版本。
    pub(super) async fn publish(&self, remote: &Remote, snapshot: Value) -> Result<String, String> {
        let mut blocks = Blocks::new();
        let next = Manifest::pack(snapshot, &mut blocks)?;
        let bytes = next.encode()?;
        let fingerprint = digest(&bytes);
        if self.current.as_ref() == Some(&next) {
            return Ok(fingerprint);
        }
        let existing: HashSet<_> = self.current.iter().flat_map(Manifest::ids).collect();
        if let Remote::Git(remote) = remote {
            let mut files = Vec::new();
            for (id, raw) in blocks {
                if !existing.contains(&id) {
                    let key = format!("{id}.gz");
                    let data = match remote.get(&key).await? {
                        Some((bytes, _)) => {
                            if decompress(&bytes, BLOCK_SIZE)? != raw {
                                return Err("同名云端数据块损坏，请检查同步目录".into());
                            }
                            continue;
                        }
                        None => compress(&raw)?,
                    };
                    files.push((key, data));
                }
            }
            files.push((MANIFEST.into(), bytes));
            remote.publish(files).await?;
            return Ok(fingerprint);
        }
        let Remote::Http(remote) = remote else {
            unreachable!()
        };
        for (id, raw) in blocks {
            if existing.contains(&id) {
                continue;
            }
            let key = format!("{id}.gz");
            match remote.put(&key, compress(&raw)?, None).await {
                Err(message) if message == "conflict" => {
                    let (bytes, _) = remote.get(&key).await?.ok_or("数据块已被移除，请重试")?;
                    if decompress(&bytes, BLOCK_SIZE)? != raw {
                        return Err("同名云端数据块损坏，请检查同步目录".into());
                    }
                }
                result => result?,
            }
        }
        remote.put(MANIFEST, bytes, self.tag.as_deref()).await?;
        Ok(fingerprint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 改动单题保留大词本分块，且跨块的 UTF-8 文本可无损恢复。
    #[test]
    fn only_changed_session_replaces_a_block() {
        let mut data = json!({"tasks":[{"words":["单词".repeat(BLOCK_SIZE/4)],"logs":[],"progress":{},"learn":null}]});
        let mut blocks = Blocks::new();
        let before = Manifest::pack(data.clone(), &mut blocks).unwrap();
        assert_eq!(before.unpack(&blocks).unwrap(), data);
        let count = blocks.len();
        data["tasks"][0]["learn"] = json!({"draft":"a"});
        let after = Manifest::pack(data.clone(), &mut blocks).unwrap();
        assert_eq!(after.tables, before.tables);
        assert_eq!(blocks.len(), count + 1);
        assert_eq!(after.unpack(&blocks).unwrap(), data);
        blocks.remove(&after.body[0]);
        assert!(after.unpack(&blocks).is_err());
    }
}
