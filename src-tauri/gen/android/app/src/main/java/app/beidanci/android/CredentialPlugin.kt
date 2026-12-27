package app.beidanci.android

import android.app.Activity
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import android.util.Base64
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.io.FileNotFoundException
import java.security.KeyStore
import java.security.MessageDigest
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** Rust 负责凭据版本切换，原生层仅在应用私有目录中保存每个槽位的认证密文。 */
@TauriPlugin
class CredentialPlugin(activity: Activity) : Plugin(activity) {
  /** 加密文件不随应用数据迁移，密钥也始终保留在本机。 */
  private val directory = activity.noBackupFilesDir
  /** 同一应用的发音和同步凭据通过附加认证数据区分。 */
  private val alias = "beidanci.credentials.v1"

  /** 仅在首次写入时生成密钥，避免读取失败时悄悄替换旧密钥。 */
  private fun key(create: Boolean): SecretKey {
    val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
    val existing = store.getKey(alias, null) as SecretKey?
    if (existing != null) return existing
    check(create)
    val spec = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
      .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
      .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
      .setKeySize(256)
      .build()
    return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run {
      init(spec)
      generateKey()
    }
  }

  /** 串行访问密钥和文件，服务名与账号的摘要同时绑定文件名和认证数据。 */
  @Synchronized
  private fun access(invoke: Invoke, action: (AtomicFile, ByteArray, JSObject) -> Unit) {
    try {
      val args = invoke.getArgs()
      val name = args.getString("service") + '\u0000' + args.getString("account")
      val scope = MessageDigest.getInstance("SHA-256").digest(name.toByteArray())
      val id = Base64.encodeToString(scope, Base64.NO_WRAP or Base64.URL_SAFE or Base64.NO_PADDING)
      action(AtomicFile(File(directory, "cred-$id")), scope, args)
    } catch (_: Exception) {
      invoke.reject("无法访问 Android 密钥库。")
    }
  }

  /** 前 12 字节为 AndroidKeyStore 随机生成的 GCM 初始向量，余下为密文和认证标签。 */
  @Command
  fun read(invoke: Invoke) = access(invoke) { file, scope, _ ->
    val bytes = try {
      file.readFully()
    } catch (_: FileNotFoundException) {
      invoke.reject("凭据不存在。", "NOT_FOUND")
      return@access
    }
    val cipher = Cipher.getInstance("AES/GCM/NoPadding")
    cipher.init(Cipher.DECRYPT_MODE, key(false), GCMParameterSpec(128, bytes, 0, 12))
    cipher.updateAAD(scope)
    val secret = cipher.doFinal(bytes, 12, bytes.size - 12).toString(Charsets.UTF_8)
    invoke.resolve(JSObject().apply { put("secret", secret) })
  }

  /** 完整写入新槽位后才通知 Rust 切换数据库中的版本。 */
  @Command
  fun write(invoke: Invoke) = access(invoke) { file, scope, args ->
    val cipher = Cipher.getInstance("AES/GCM/NoPadding")
    cipher.init(Cipher.ENCRYPT_MODE, key(true))
    cipher.updateAAD(scope)
    val bytes = cipher.iv + cipher.doFinal(args.getString("secret").toByteArray())
    val stream = file.startWrite()
    try {
      stream.write(bytes)
      file.finishWrite(stream)
    } catch (error: Exception) {
      file.failWrite(stream)
      throw error
    }
    check(file.readFully().contentEquals(bytes))
    invoke.resolve()
  }

  /** 清除当前槽位，重复断开连接也能成功。 */
  @Command
  fun delete(invoke: Invoke) = access(invoke) { file, _, _ ->
    file.delete()
    check(!file.baseFile.exists())
    invoke.resolve()
  }
}
