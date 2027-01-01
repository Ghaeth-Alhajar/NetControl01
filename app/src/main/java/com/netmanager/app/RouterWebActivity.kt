package com.netmanager.app

import android.annotation.SuppressLint
import android.net.http.SslError
import android.os.Bundle
import android.view.View
import android.webkit.SslErrorHandler
import android.webkit.WebChromeClient
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.TextView
import android.widget.Toast
import androidx.appcompat.app.AppCompatActivity
import com.google.android.material.appbar.MaterialToolbar
import com.google.android.material.button.MaterialButton
import com.google.android.material.progressindicator.LinearProgressIndicator
import org.json.JSONObject

class RouterWebActivity : AppCompatActivity() {

    private lateinit var webView: WebView
    private lateinit var progressBar: LinearProgressIndicator
    private var adminUser: String = ""
    private var adminPass: String = ""

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_router_web)

        val gateway = intent.getStringExtra("gateway_ip")?.trim().orEmpty().ifBlank { "192.168.1.1" }
        adminUser = intent.getStringExtra("admin_user").orEmpty()
        adminPass = intent.getStringExtra("admin_pass").orEmpty()
        val targetDeviceHint = intent.getStringExtra("target_hint").orEmpty()

        val toolbar: MaterialToolbar = findViewById(R.id.webToolbar)
        toolbar.title = "لوحة الراوتر ($gateway)"

        val tvHint: TextView = findViewById(R.id.tvWebTargetDeviceHint)
        if (targetDeviceHint.isNotBlank()) {
            tvHint.text = targetDeviceHint
        }

        progressBar = findViewById(R.id.webProgressBar)
        webView = findViewById(R.id.routerWebView)

        webView.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            useWideViewPort = true
            loadWithOverviewMode = true
            builtInZoomControls = true
            displayZoomControls = false
            mixedContentMode = WebSettings.MIXED_CONTENT_ALWAYS_ALLOW
        }

        webView.webChromeClient = object : WebChromeClient() {
            override fun onProgressChanged(view: WebView?, newProgress: Int) {
                progressBar.visibility = if (newProgress < 100) View.VISIBLE else View.GONE
            }
        }

        webView.webViewClient = object : WebViewClient() {
            override fun onPageFinished(view: WebView?, url: String?) {
                super.onPageFinished(view, url)
                if (adminPass.isNotBlank()) {
                    injectCredentials()
                }
            }

            @SuppressLint("WebViewClientOnReceivedSslError")
            override fun onReceivedSslError(
                view: WebView?,
                handler: SslErrorHandler?,
                error: SslError?
            ) {
                val url = error?.url.orEmpty()
                if (url.contains("192.168.") || url.contains("10.") || url.contains("172.")) {
                    handler?.proceed()
                } else {
                    handler?.cancel()
                }
            }
        }

        findViewById<MaterialButton>(R.id.btnWebAutoFillLogin).setOnClickListener {
            injectCredentials()
            Toast.makeText(this, "تمت تعبئة بيانات مدير الراوتر المحفوظة", Toast.LENGTH_SHORT).show()
        }

        findViewById<MaterialButton>(R.id.btnWebReload).setOnClickListener {
            webView.reload()
        }

        findViewById<MaterialButton>(R.id.btnWebClose).setOnClickListener {
            finish()
        }

        val targetUrl = if (gateway.startsWith("http")) gateway else "http://$gateway"
        webView.loadUrl(targetUrl)
    }

    private fun injectCredentials() {
        val safeUser = JSONObject.quote(adminUser)
        val safePass = JSONObject.quote(adminPass)
        val js = "(function() {" +
            "var u = " + safeUser + ";" +
            "var p = " + safePass + ";" +
            "var inputs = document.querySelectorAll('input');" +
            "for (var i = 0; i < inputs.length; i++) {" +
            "  var el = inputs[i];" +
            "  var t = (el.type || '').toLowerCase();" +
            "  var idName = ((el.id || '') + ' ' + (el.name || '')).toLowerCase();" +
            "  if (t === 'password' && p) {" +
            "    el.value = p;" +
            "    el.dispatchEvent(new Event('input', { bubbles: true }));" +
            "    el.dispatchEvent(new Event('change', { bubbles: true }));" +
            "  } else if ((t === 'text' || t === '') && u && (idName.indexOf('user') !== -1 || idName.indexOf('name') !== -1 || idName.indexOf('login') !== -1)) {" +
            "    el.value = u;" +
            "    el.dispatchEvent(new Event('input', { bubbles: true }));" +
            "    el.dispatchEvent(new Event('change', { bubbles: true }));" +
            "  }" +
            "}" +
            "})();"
        webView.evaluateJavascript(js, null)
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        if (this::webView.isInitialized && webView.canGoBack()) {
            webView.goBack()
        } else {
            super.onBackPressed()
        }
    }
}
