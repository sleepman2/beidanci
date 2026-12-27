package app.beidanci.android

import android.os.Bundle
import android.view.View
import android.webkit.WebView
import androidx.activity.addCallback
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

/** 手机的系统返回手势交给当前页面处理，首页保留在后台。 */
class MainActivity : TauriActivity() {
  /** 部分 WebView 的底部安全区恒为零，由原生容器统一避开系统栏、挖孔和键盘。 */
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    val content = findViewById<View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val area = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or
          WindowInsetsCompat.Type.ime()
      )
      view.setPadding(area.left, area.top, area.right, area.bottom)
      WindowInsetsCompat.CONSUMED
    }
    ViewCompat.requestApplyInsets(content)
  }

  /** 弹窗、学习页和设置页同步取消事件后，由 Vue 完成保存和导航。 */
  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    onBackPressedDispatcher.addCallback(this) {
      webView.evaluateJavascript(
        "window.dispatchEvent(new Event('beidanci-back', { cancelable: true }))"
      ) { unhandled ->
        if (unhandled == "true") moveTaskToBack(true)
      }
    }
  }
}
