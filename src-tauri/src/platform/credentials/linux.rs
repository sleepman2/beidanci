//! Linux 凭据存放在桌面默认密钥环，解锁由用户在系统中完成。

use std::collections::HashMap;

use dbus_secret_service::{EncryptionType, Item, SecretService};

use super::CredentialError;

/// 同步和发音可能在数据库事务内调用，禁止等待系统解锁弹窗阻塞学习。
fn connect() -> Result<SecretService, CredentialError> {
    SecretService::connect_with_max_prompt_timeout(EncryptionType::Dh, 0)
        .map_err(|_| CredentialError::Unavailable)
}

/// 沿用 keyring 的默认目标、服务名和账号，区分同步与语音的版本槽位。
fn attributes<'a>(service: &'a str, account: &'a str) -> HashMap<&'a str, &'a str> {
    HashMap::from([
        ("target", "default"),
        ("service", service),
        ("username", account),
    ])
}

/// 只操作唯一匹配的已解锁条目，锁定的密钥仍然存在。
fn entry<'a>(
    store: &'a SecretService,
    service: &str,
    account: &str,
) -> Result<Item<'a>, CredentialError> {
    let mut items = store
        .search_items(attributes(service, account))
        .map_err(|_| CredentialError::Unavailable)?;
    if !items.locked.is_empty() {
        return Err(CredentialError::Unavailable);
    }
    if items.unlocked.len() > 1 {
        return Err(CredentialError::Failed);
    }
    items.unlocked.pop().ok_or(CredentialError::NotFound)
}

/// 读取应用保存的 UTF-8 文本，避免向界面传递原始密钥或底层错误。
pub(super) fn read(service: &str, account: &str) -> Result<String, CredentialError> {
    let store = connect()?;
    let bytes = entry(&store, service, account)?
        .get_secret()
        .map_err(|_| CredentialError::Failed)?;
    String::from_utf8(bytes).map_err(|_| CredentialError::Failed)
}

/// 在默认密钥环原子创建或替换同一槽位，锁定时交由调用方回滚配置。
pub(super) fn write(service: &str, account: &str, secret: &str) -> Result<(), CredentialError> {
    let store = connect()?;
    let collection = store
        .get_default_collection()
        .map_err(|_| CredentialError::Unavailable)?;
    if collection
        .is_locked()
        .map_err(|_| CredentialError::Unavailable)?
    {
        return Err(CredentialError::Unavailable);
    }
    collection
        .create_item(
            &format!("拾词 · {service}"),
            attributes(service, account),
            secret.as_bytes(),
            true,
            "text/plain",
        )
        .map_err(|_| CredentialError::Failed)?;
    Ok(())
}

/// 仅删除当前服务和账号对应的密钥，缺失由公共接口按幂等成功处理。
pub(super) fn delete(service: &str, account: &str) -> Result<(), CredentialError> {
    let store = connect()?;
    entry(&store, service, account)?
        .delete()
        .map_err(|_| CredentialError::Failed)
}
