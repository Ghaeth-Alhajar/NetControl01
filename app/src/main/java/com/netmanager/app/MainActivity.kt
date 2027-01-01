package com.netmanager.app

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Bundle
import android.text.Editable
import android.text.TextWatcher
import android.view.LayoutInflater
import android.view.View
import android.widget.ArrayAdapter
import android.widget.EditText
import android.widget.Spinner
import android.widget.TextView
import android.widget.Toast
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AlertDialog
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat
import androidx.lifecycle.lifecycleScope
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import com.google.android.material.button.MaterialButton
import com.google.android.material.progressindicator.LinearProgressIndicator
import com.google.android.material.textfield.TextInputEditText
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

class MainActivity : AppCompatActivity() {

    private val rustBridge = RustBridge()
    private lateinit var deviceAdapter: DeviceAdapter

    private lateinit var progressBar: LinearProgressIndicator
    private lateinit var tvRootAndEngineBadge: TextView
    private lateinit var tvDetectedRouterModel: TextView
    private lateinit var tvLocalSsid: TextView
    private lateinit var tvLocalIp: TextView
    private lateinit var tvLocalDns: TextView
    private lateinit var tvLocalSignal: TextView
    private lateinit var spinnerRouterType: Spinner
    private lateinit var etGatewayIp: TextInputEditText
    private lateinit var etUsername: TextInputEditText
    private lateinit var etPassword: TextInputEditText
    private lateinit var tvWifiPasswordValue: TextView
    private lateinit var tvWifiSecurityValue: TextView
    private lateinit var tvDevicesHeader: TextView
    private lateinit var tvDevicesStats: TextView
    private lateinit var etSearchDevices: TextInputEditText

    private var allDevices: List<NetworkDevice> = emptyList()
    private var currentWifiPassword: String = ""
    private var isWifiPasswordVisible: Boolean = true
    private var currentLocalSsid: String = ""

    private val routerTypeKeys = listOf("auto_scan", "root_direct", "mikrotik", "openwrt", "demo")
    private val routerTypeLabels = listOf(
        "الفحص الذكي الحقيقي للشبكة (تلقائي - موصى به)",
        "وضع الروت المباشر بدون راوتر (Root / Magisk)",
        "راوتر MikroTik (RouterOS v7 REST)",
        "راوتر OpenWrt (ubus JSON-RPC)",
        "وضع التجربة الافتراضي (للمعاينة فقط)"
    )

    private val locationPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) {
        refreshLocalWifiUI(autoFetchRouter = true)
    }

    private var networkCallbackRegistered = false
    private val wifiNetworkCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            runOnUiThread {
                refreshLocalWifiUI(autoFetchRouter = false)
            }
        }

        override fun onLost(network: Network) {
            runOnUiThread {
                refreshLocalWifiUI(autoFetchRouter = false)
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_main)

        bindViews()
        setupSpinnerAndSavedPrefs()
        setupRecyclerView()
        setupSearchFilter()
        setupClickListeners()
        checkRootInBackground()
        requestLocationPermissionIfNeeded()
    }

    override fun onStart() {
        super.onStart()
        registerWifiMonitor()
    }

    override fun onStop() {
        super.onStop()
        unregisterWifiMonitor()
    }

    private fun bindViews() {
        progressBar = findViewById(R.id.progressBar)
        tvRootAndEngineBadge = findViewById(R.id.tvRootAndEngineBadge)
        tvDetectedRouterModel = findViewById(R.id.tvDetectedRouterModel)
        tvLocalSsid = findViewById(R.id.tvLocalSsid)
        tvLocalIp = findViewById(R.id.tvLocalIp)
        tvLocalDns = findViewById(R.id.tvLocalDns)
        tvLocalSignal = findViewById(R.id.tvLocalSignal)
        spinnerRouterType = findViewById(R.id.spinnerRouterType)
        etGatewayIp = findViewById(R.id.etGatewayIp)
        etUsername = findViewById(R.id.etUsername)
        etPassword = findViewById(R.id.etPassword)
        tvWifiPasswordValue = findViewById(R.id.tvWifiPasswordValue)
        tvWifiSecurityValue = findViewById(R.id.tvWifiSecurityValue)
        tvDevicesHeader = findViewById(R.id.tvDevicesHeader)
        tvDevicesStats = findViewById(R.id.tvDevicesStats)
        etSearchDevices = findViewById(R.id.etSearchDevices)
    }

    private fun setupSpinnerAndSavedPrefs() {
        val adapter = ArrayAdapter(
            this,
            android.R.layout.simple_spinner_item,
            routerTypeLabels
        )
        adapter.setDropDownViewResource(android.R.layout.simple_spinner_dropdown_item)
        spinnerRouterType.adapter = adapter

        val savedMode = AppPrefs.getRouterMode(this)
        val idx = routerTypeKeys.indexOf(savedMode).takeIf { it >= 0 } ?: 0
        spinnerRouterType.setSelection(idx)

        etUsername.setText(AppPrefs.getAdminUser(this))
        etPassword.setText(AppPrefs.getAdminPass(this))
    }

    private fun setupRecyclerView() {
        val rvDevices: RecyclerView = findViewById(R.id.rvDevices)
        deviceAdapter = DeviceAdapter(
            onToggleBlock = { device -> performToggleBlock(device) },
            onConfigureSpeed = { device -> showSpeedLimitDialog(device) },
            onRenameDevice = { device -> showRenameDeviceDialog(device) }
        )
        rvDevices.layoutManager = LinearLayoutManager(this)
        rvDevices.adapter = deviceAdapter
    }

    private fun setupSearchFilter() {
        etSearchDevices.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
            override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {
                filterAndRenderDevices()
            }
            override fun afterTextChanged(s: Editable?) {}
        })
    }

    private fun setupClickListeners() {
        findViewById<MaterialButton>(R.id.btnRefreshLocal).setOnClickListener {
            refreshLocalWifiUI(autoFetchRouter = true)
        }

        findViewById<MaterialButton>(R.id.btnOpenSmartRouterPanel).setOnClickListener {
            openSmartRouterWebActivity(hint = "")
        }

        findViewById<MaterialButton>(R.id.btnConnectAndFetch).setOnClickListener {
            saveCurrentRouterPrefs()
            connectAndLoadAll()
        }

        findViewById<MaterialButton>(R.id.btnRefreshDevices).setOnClickListener {
            loadConnectedDevicesOnly()
        }

        findViewById<MaterialButton>(R.id.btnToggleShowWifiPass).setOnClickListener {
            if (currentWifiPassword.isBlank()) {
                Toast.makeText(
                    this,
                    "استخدم زر (فك باركود Wi-Fi) أو لوحة الراوتر الذكية إذا كان الهاتف بدون روت",
                    Toast.LENGTH_LONG
                ).show()
            } else {
                isWifiPasswordVisible = !isWifiPasswordVisible
                updateWifiPasswordLabel()
            }
        }

        findViewById<MaterialButton>(R.id.btnCopyWifiPass).setOnClickListener {
            if (currentWifiPassword.isBlank()) {
                Toast.makeText(this, "لا توجد كلمة مرور محفوظة لنسخها بعد", Toast.LENGTH_SHORT).show()
            } else {
                copyToClipboard("WiFi Password", currentWifiPassword)
                Toast.makeText(this, "تم نسخ كلمة مرور الشبكة", Toast.LENGTH_SHORT).show()
            }
        }

        findViewById<MaterialButton>(R.id.btnImportWifiQr).setOnClickListener {
            showDecodeWifiQrDialog()
        }
    }

    private fun checkRootInBackground() {
        lifecycleScope.launch {
            val rootJson = withContext(Dispatchers.IO) {
                rustBridge.checkRootStatus()
            }
            val obj = JSONObject(rootJson)
            val label = obj.optString("label", "محرك Rust نشط")
            tvRootAndEngineBadge.text = "حالة النظام: $label"
        }
    }

    private fun openSmartRouterWebActivity(hint: String) {
        saveCurrentRouterPrefs()
        val gw = etGatewayIp.text?.toString()?.trim().orEmpty().ifBlank { "192.168.1.1" }
        val user = etUsername.text?.toString()?.trim().orEmpty()
        val pass = etPassword.text?.toString().orEmpty()

        val intent = Intent(this, RouterWebActivity::class.java).apply {
            putExtra("gateway_ip", gw)
            putExtra("admin_user", user)
            putExtra("admin_pass", pass)
            putExtra("target_hint", hint)
        }
        startActivity(intent)
    }

    private fun saveCurrentRouterPrefs() {
        AppPrefs.saveRouterConfig(
            context = this,
            modeKey = selectedRouterType(),
            gateway = etGatewayIp.text?.toString()?.trim().orEmpty(),
            username = etUsername.text?.toString()?.trim().orEmpty(),
            password = etPassword.text?.toString().orEmpty()
        )
    }

    private fun copyToClipboard(label: String, value: String) {
        val clipboard = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        clipboard.setPrimaryClip(ClipData.newPlainText(label, value))
    }

    private fun requestLocationPermissionIfNeeded() {
        val granted = ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.ACCESS_FINE_LOCATION
        ) == PackageManager.PERMISSION_GRANTED

        if (granted) {
            refreshLocalWifiUI(autoFetchRouter = true)
        } else {
            locationPermissionLauncher.launch(
                arrayOf(
                    Manifest.permission.ACCESS_FINE_LOCATION,
                    Manifest.permission.ACCESS_COARSE_LOCATION
                )
            )
        }
    }

    private fun registerWifiMonitor() {
        if (networkCallbackRegistered) return
        val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        val request = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            .build()
        try {
            cm.registerNetworkCallback(request, wifiNetworkCallback)
            networkCallbackRegistered = true
        } catch (_: Exception) {
        }
    }

    private fun unregisterWifiMonitor() {
        if (!networkCallbackRegistered) return
        val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        try {
            cm.unregisterNetworkCallback(wifiNetworkCallback)
        } catch (_: Exception) {
        }
        networkCallbackRegistered = false
    }

    private fun selectedRouterType(): String {
        val idx = spinnerRouterType.selectedItemPosition
        return routerTypeKeys.getOrElse(idx) { "auto_scan" }
    }

    private fun refreshLocalWifiUI(autoFetchRouter: Boolean) {
        val snap = LocalWifiHelper.readCurrentWifi(this)
        currentLocalSsid = snap.ssid
        tvLocalSsid.text = "اسم الشبكة: ${snap.ssid}"
        tvLocalIp.text = "عنوان هاتفك: ${snap.localIp}   |   بوابة الراوتر: ${snap.gatewayIp}"
        tvLocalDns.text = "خوادم DNS: ${snap.dnsServers}"

        val band = when {
            snap.frequencyMhz >= 5900 -> "6 GHz"
            snap.frequencyMhz >= 4900 -> "5 GHz"
            snap.frequencyMhz >= 2400 -> "2.4 GHz"
            else -> "--"
        }
        tvLocalSignal.text = "سرعة الربط: ${snap.linkSpeedMbps} Mbps  |  النطاق: $band  |  جودة الإشارة: ${snap.signalPercent}% (${snap.rssiDbm} dBm)"

        if (snap.gatewayIp.isNotBlank() && snap.gatewayIp != "غير متاح") {
            etGatewayIp.setText(snap.gatewayIp)
        }

        val cachedPass = AppPrefs.getSavedWifiPasswordForSsid(this, snap.ssid)
        if (cachedPass.isNotBlank()) {
            currentWifiPassword = cachedPass
            updateWifiPasswordLabel()
            tvWifiSecurityValue.text = "المصدر: محفوظة لهذه الشبكة على الهاتف"
        }

        if (autoFetchRouter) {
            connectAndLoadAll()
        }
    }

    private fun updateWifiPasswordLabel() {
        if (currentWifiPassword.isBlank()) {
            tvWifiPasswordValue.text = "كلمة مرور الواي فاي: غير مستخرجة بعد (اضغط فك باركود Wi-Fi أو لوحة الراوتر)"
        } else {
            val shown = if (isWifiPasswordVisible) currentWifiPassword else "••••••••••••"
            tvWifiPasswordValue.text = "كلمة مرور الواي فاي: $shown"
        }
    }

    private fun showDecodeWifiQrDialog() {
        val input = EditText(this).apply {
            hint = "مثال: WIFI:S:MyNetwork;T:WPA;P:12345678;;"
            setPadding(40, 32, 40, 32)
        }

        AlertDialog.Builder(this)
            .setTitle("استخراج وحفظ كلمة مرور الواي فاي")
            .setMessage("في أندرويد 10+ بدون روت: افتح إعدادات الواي فاي > مشاركة الشبكة (QR)، ثم انسخ نص الباركود أو اكتب كلمة المرور هنا لحفظها لهذه الشبكة:")
            .setView(input)
            .setPositiveButton("استخراج وحفظ") { _, _ ->
                val raw = input.text?.toString()?.trim().orEmpty()
                if (raw.startsWith("WIFI:", ignoreCase = true)) {
                    val resJson = rustBridge.parseWifiQrPayload(raw)
                    val obj = JSONObject(resJson)
                    if (obj.optBoolean("success", false)) {
                        val ssid = obj.optString("ssid", currentLocalSsid).ifBlank { currentLocalSsid }
                        val pass = obj.optString("password", "")
                        currentWifiPassword = pass
                        isWifiPasswordVisible = true
                        AppPrefs.saveWifiPasswordForSsid(this, ssid, pass)
                        updateWifiPasswordLabel()
                        tvWifiSecurityValue.text = "التشفير: ${obj.optString("security")}  |  تم الاستخراج من باركود الواي فاي"
                        Toast.makeText(this, "تم استخراج وحفظ كلمة المرور بنجاح", Toast.LENGTH_SHORT).show()
                    } else {
                        Toast.makeText(this, obj.optString("message"), Toast.LENGTH_LONG).show()
                    }
                } else if (raw.isNotBlank()) {
                    currentWifiPassword = raw
                    isWifiPasswordVisible = true
                    AppPrefs.saveWifiPasswordForSsid(this, currentLocalSsid, raw)
                    updateWifiPasswordLabel()
                    tvWifiSecurityValue.text = "تم الحفظ محلياً لشبكة $currentLocalSsid"
                    Toast.makeText(this, "تم حفظ كلمة المرور للشبكة الحالية", Toast.LENGTH_SHORT).show()
                }
            }
            .setNegativeButton("إلغاء", null)
            .show()
    }

    private fun showRenameDeviceDialog(device: NetworkDevice) {
        val input = EditText(this).apply {
            hint = "مثال: هاتف أحمد / شاشة الصالة"
            setText(device.customNickname ?: "")
            setPadding(40, 32, 40, 32)
        }

        AlertDialog.Builder(this)
            .setTitle("تسمية الجهاز (${device.ip})")
            .setView(input)
            .setPositiveButton("حفظ الاسم") { _, _ ->
                val newNick = input.text?.toString()?.trim().orEmpty()
                val key = if (device.mac.contains(":")) device.mac else device.ip
                AppPrefs.saveDeviceNickname(this, key, newNick)
                allDevices = allDevices.map { d ->
                    if (d.ip == device.ip) d.copy(customNickname = if (newNick.isBlank()) null else newNick) else d
                }
                filterAndRenderDevices()
            }
            .setNeutralButton("مسح التسمية") { _, _ ->
                val key = if (device.mac.contains(":")) device.mac else device.ip
                AppPrefs.saveDeviceNickname(this, key, "")
                allDevices = allDevices.map { d ->
                    if (d.ip == device.ip) d.copy(customNickname = null) else d
                }
                filterAndRenderDevices()
            }
            .setNegativeButton("إلغاء", null)
            .show()
    }

    private fun setLoading(loading: Boolean) {
        progressBar.visibility = if (loading) View.VISIBLE else View.GONE
    }

    private fun connectAndLoadAll() {
        val rType = selectedRouterType()
        val gateway = etGatewayIp.text?.toString()?.trim().orEmpty().ifBlank { "192.168.1.1" }
        val user = etUsername.text?.toString()?.trim().orEmpty()
        val pass = etPassword.text?.toString().orEmpty()

        setLoading(true)
        lifecycleScope.launch {
            val connectJson = withContext(Dispatchers.IO) {
                rustBridge.connectRouter(rType, gateway, user, pass)
            }
            val connectObj = JSONObject(connectJson)
            if (!connectObj.optBoolean("success", false)) {
                setLoading(false)
                Toast.makeText(
                    this@MainActivity,
                    connectObj.optString("message", "فشل الاتصال"),
                    Toast.LENGTH_LONG
                ).show()
                return@launch
            }

            val detectedModel = connectObj.optString("router_model", gateway)
            tvDetectedRouterModel.text = "البوابة المكتشفة: $detectedModel"

            val wifiJson = withContext(Dispatchers.IO) {
                rustBridge.getWifiDetails(rType, gateway, user, pass, currentLocalSsid)
            }
            val wifiObj = JSONObject(wifiJson)
            if (wifiObj.optBoolean("success", false)) {
                val fetchedPass = wifiObj.optString("password", "")
                if (fetchedPass.isNotBlank()) {
                    currentWifiPassword = fetchedPass
                    isWifiPasswordVisible = true
                    AppPrefs.saveWifiPasswordForSsid(this@MainActivity, currentLocalSsid, fetchedPass)
                }
                updateWifiPasswordLabel()
                val sec = wifiObj.optString("security", "")
                val note = wifiObj.optString("note", "")
                tvWifiSecurityValue.text = "$sec  |  $note"
            }

            val devicesJson = withContext(Dispatchers.IO) {
                rustBridge.listConnectedDevices(rType, gateway, user, pass)
            }
            applyDevicesResponse(devicesJson)
            setLoading(false)
        }
    }

    private fun loadConnectedDevicesOnly() {
        val rType = selectedRouterType()
        val gateway = etGatewayIp.text?.toString()?.trim().orEmpty().ifBlank { "192.168.1.1" }
        val user = etUsername.text?.toString()?.trim().orEmpty()
        val pass = etPassword.text?.toString().orEmpty()

        setLoading(true)
        lifecycleScope.launch {
            val devicesJson = withContext(Dispatchers.IO) {
                rustBridge.listConnectedDevices(rType, gateway, user, pass)
            }
            applyDevicesResponse(devicesJson)
            setLoading(false)
        }
    }

    private fun applyDevicesResponse(rawJson: String) {
        val obj = JSONObject(rawJson)
        val msg = obj.optString("message", "")
        if (!obj.optBoolean("success", false)) {
            Toast.makeText(this, msg, Toast.LENGTH_LONG).show()
            return
        }

        val arr = obj.optJSONArray("devices")
        val list = mutableListOf<NetworkDevice>()
        if (arr != null) {
            for (i in 0 until arr.length()) {
                val d = arr.getJSONObject(i)
                val ip = d.optString("ip")
                val mac = d.optString("mac")
                val savedNick = AppPrefs.getDeviceNickname(this, ip, mac)
                list.add(
                    NetworkDevice(
                        ip = ip,
                        mac = mac,
                        hostname = d.optString("hostname", "جهاز متصل"),
                        customNickname = savedNick,
                        vendor = d.optString("vendor", "جهاز شبكة"),
                        latencyMs = d.optInt("latency_ms", 5),
                        openServices = d.optString("open_services", "متصل"),
                        isGateway = d.optBoolean("is_gateway", false),
                        isBlocked = d.optBoolean("is_blocked", false),
                        downloadLimitKbps = d.optInt("download_limit_kbps", 0),
                        uploadLimitKbps = d.optInt("upload_limit_kbps", 0),
                        statusText = d.optString("status_text", "متصل")
                    )
                )
            }
        }

        allDevices = list
        filterAndRenderDevices()
        if (msg.isNotBlank()) {
            Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()
        }
    }

    private fun filterAndRenderDevices() {
        val query = etSearchDevices.text?.toString()?.trim()?.lowercase().orEmpty()
        val filtered = if (query.isBlank()) {
            allDevices
        } else {
            allDevices.filter { d ->
                d.displayName().lowercase().contains(query) ||
                    d.ip.lowercase().contains(query) ||
                    d.mac.lowercase().contains(query) ||
                    d.vendor.lowercase().contains(query)
            }
        }

        val total = allDevices.size
        val blockedCount = allDevices.count { it.isBlocked }
        val limitedCount = allDevices.count { !it.isBlocked && (it.downloadLimitKbps > 0 || it.uploadLimitKbps > 0) }
        val activeCount = (total - blockedCount).coerceAtLeast(0)

        tvDevicesHeader.text = "الأجهزة المكتشفة على الشبكة (${filtered.size})"
        tvDevicesStats.text = "متصل نشط: $activeCount   |   محدد السرعة: $limitedCount   |   محظور: $blockedCount"
        deviceAdapter.submitList(filtered)
    }

    private fun promptOpenRouterPanelForDevice(device: NetworkDevice, actionTitle: String, reason: String) {
        val copyTarget = if (device.mac.contains(":")) device.mac else device.ip
        copyToClipboard("Target Device", copyTarget)

        AlertDialog.Builder(this)
            .setTitle(actionTitle)
            .setMessage("$reason

تم نسخ عنوان الجهاز ($copyTarget) إلى الحافظة تلقائياً. هل تريد فتح لوحة الراوتر الذكية الآن مع تعبئة بيانات الدخول؟")
            .setPositiveButton("فتح لوحة الراوتر الذكية") { _, _ ->
                openSmartRouterWebActivity(
                    hint = "الجهاز المستهدف: ${device.displayName()} | IP: ${device.ip} (تم النسخ للحافظة - الصقه في قسم MAC Filter أو Bandwidth Control)"
                )
            }
            .setNegativeButton("إغلاق", null)
            .show()
    }

    private fun performToggleBlock(device: NetworkDevice) {
        val rType = selectedRouterType()
        val gateway = etGatewayIp.text?.toString()?.trim().orEmpty().ifBlank { "192.168.1.1" }
        val user = etUsername.text?.toString()?.trim().orEmpty()
        val pass = etPassword.text?.toString().orEmpty()
        val targetBlock = !device.isBlocked

        setLoading(true)
        lifecycleScope.launch {
            val resJson = withContext(Dispatchers.IO) {
                rustBridge.toggleBlockDevice(
                    rType,
                    gateway,
                    user,
                    pass,
                    device.mac,
                    device.ip,
                    targetBlock
                )
            }
            val resObj = JSONObject(resJson)
            setLoading(false)

            if (resObj.optBoolean("needs_router_panel", false)) {
                promptOpenRouterPanelForDevice(
                    device = device,
                    actionTitle = "فصل الجهاز عبر لوحة الراوتر",
                    reason = resObj.optString("message")
                )
                return@launch
            }

            Toast.makeText(
                this@MainActivity,
                resObj.optString("message", ""),
                Toast.LENGTH_LONG
            ).show()

            if (resObj.optBoolean("success", false)) {
                loadConnectedDevicesOnly()
            }
        }
    }

    private fun showSpeedLimitDialog(device: NetworkDevice) {
        val dialogView = LayoutInflater.from(this).inflate(R.layout.dialog_speed_limit, null)
        val tvTitle: TextView = dialogView.findViewById(R.id.tvDialogDeviceTitle)
        val etDown: TextInputEditText = dialogView.findViewById(R.id.etCustomDownload)
        val etUp: TextInputEditText = dialogView.findViewById(R.id.etCustomUpload)

        tvTitle.text = "تبطيء سرعة: ${device.displayName()} (${device.ip})"
        if (device.downloadLimitKbps > 0) etDown.setText(device.downloadLimitKbps.toString())
        if (device.uploadLimitKbps > 0) etUp.setText(device.uploadLimitKbps.toString())

        dialogView.findViewById<MaterialButton>(R.id.btnPreset256k).setOnClickListener {
            etDown.setText("256")
            etUp.setText("128")
        }
        dialogView.findViewById<MaterialButton>(R.id.btnPreset512k).setOnClickListener {
            etDown.setText("512")
            etUp.setText("256")
        }
        dialogView.findViewById<MaterialButton>(R.id.btnPreset1m).setOnClickListener {
            etDown.setText("1024")
            etUp.setText("512")
        }
        dialogView.findViewById<MaterialButton>(R.id.btnPreset2m).setOnClickListener {
            etDown.setText("2048")
            etUp.setText("1024")
        }

        AlertDialog.Builder(this)
            .setView(dialogView)
            .setPositiveButton("تطبيق السرعة") { _, _ ->
                val down = etDown.text?.toString()?.toIntOrNull() ?: 1024
                val up = etUp.text?.toString()?.toIntOrNull() ?: 512
                applySpeedLimit(device, down, up)
            }
            .setNeutralButton("إلغاء التبطيء (سرعة كاملة)") { _, _ ->
                applySpeedLimit(device, 0, 0)
            }
            .setNegativeButton("إغلاق", null)
            .show()
    }

    private fun applySpeedLimit(device: NetworkDevice, downKbps: Int, upKbps: Int) {
        val rType = selectedRouterType()
        val gateway = etGatewayIp.text?.toString()?.trim().orEmpty().ifBlank { "192.168.1.1" }
        val user = etUsername.text?.toString()?.trim().orEmpty()
        val pass = etPassword.text?.toString().orEmpty()

        setLoading(true)
        lifecycleScope.launch {
            val resJson = withContext(Dispatchers.IO) {
                rustBridge.setDeviceSpeedLimit(
                    rType,
                    gateway,
                    user,
                    pass,
                    device.ip,
                    device.mac,
                    downKbps,
                    upKbps
                )
            }
            val resObj = JSONObject(resJson)
            setLoading(false)

            if (resObj.optBoolean("needs_router_panel", false)) {
                promptOpenRouterPanelForDevice(
                    device = device,
                    actionTitle = "تحديد السرعة عبر لوحة الراوتر",
                    reason = resObj.optString("message")
                )
                return@launch
            }

            Toast.makeText(
                this@MainActivity,
                resObj.optString("message", ""),
                Toast.LENGTH_LONG
            ).show()

            if (resObj.optBoolean("success", false)) {
                loadConnectedDevicesOnly()
            }
        }
    }
}
