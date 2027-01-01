package com.netmanager.app

import android.content.Context

object AppPrefs {
    private const val PREF_NAME = "rust_net_manager_v2_prefs"

    fun saveRouterConfig(
        context: Context,
        modeKey: String,
        gateway: String,
        username: String,
        password: String
    ) {
        context.getSharedPreferences(PREF_NAME, Context.MODE_PRIVATE).edit()
            .putString("router_mode", modeKey)
            .putString("gateway_ip", gateway)
            .putString("admin_user", username)
            .putString("admin_pass", password)
            .apply()
    }

    fun getRouterMode(context: Context): String {
        return context.getSharedPreferences(PREF_NAME, Context.MODE_PRIVATE)
            .getString("router_mode", "auto_scan") ?: "auto_scan"
    }

    fun getAdminUser(context: Context): String {
        return context.getSharedPreferences(PREF_NAME, Context.MODE_PRIVATE)
            .getString("admin_user", "admin") ?: "admin"
    }

    fun getAdminPass(context: Context): String {
        return context.getSharedPreferences(PREF_NAME, Context.MODE_PRIVATE)
            .getString("admin_pass", "") ?: ""
    }

    fun saveWifiPasswordForSsid(context: Context, ssid: String, password: String) {
        if (ssid.isBlank() || password.isBlank()) return
        context.getSharedPreferences(PREF_NAME, Context.MODE_PRIVATE).edit()
            .putString("wifi_pass_$ssid", password)
            .apply()
    }

    fun getSavedWifiPasswordForSsid(context: Context, ssid: String): String {
        if (ssid.isBlank()) return ""
        return context.getSharedPreferences(PREF_NAME, Context.MODE_PRIVATE)
            .getString("wifi_pass_$ssid", "") ?: ""
    }

    fun saveDeviceNickname(context: Context, key: String, nickname: String) {
        context.getSharedPreferences(PREF_NAME, Context.MODE_PRIVATE).edit()
            .putString("nick_$key", nickname.trim())
            .apply()
    }

    fun getDeviceNickname(context: Context, ip: String, mac: String): String? {
        val prefs = context.getSharedPreferences(PREF_NAME, Context.MODE_PRIVATE)
        if (mac.contains(":")) {
            val byMac = prefs.getString("nick_$mac", null)
            if (!byMac.isNullOrBlank()) return byMac
        }
        return prefs.getString("nick_$ip", null)?.takeIf { it.isNotBlank() }
    }
}
