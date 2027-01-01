package com.netmanager.app

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.wifi.WifiManager
import java.net.Inet4Address
import java.util.Locale

object LocalWifiHelper {

    @Suppress("DEPRECATION")
    fun readCurrentWifi(context: Context): LocalNetworkSnapshot {
        val appCtx = context.applicationContext
        val cm = appCtx.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        val wm = appCtx.getSystemService(Context.WIFI_SERVICE) as WifiManager

        val activeNetwork = cm.activeNetwork
        val caps = activeNetwork?.let { cm.getNetworkCapabilities(it) }
        val isWifi = caps?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) == true
        val isConnected = caps?.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) == true || isWifi

        val wifiInfo = wm.connectionInfo
        val rawSsid = wifiInfo?.ssid?.removePrefix(""")?.removeSuffix(""") ?: ""
        val cleanSsid = if (rawSsid.isBlank() || rawSsid.contains("unknown ssid", ignoreCase = true)) {
            if (isWifi) "شبكة واي فاي متصلة (شغّل الموقع GPS لعرض الاسم)" else "غير متصل بالواي فاي"
        } else {
            rawSsid
        }

        var localIp = ""
        var gatewayIp = ""
        val dnsList = mutableListOf<String>()

        val linkProps = activeNetwork?.let { cm.getLinkProperties(it) }
        if (linkProps != null) {
            for (addr in linkProps.linkAddresses) {
                val inet = addr.address
                if (inet is Inet4Address && !inet.isLoopbackAddress) {
                    localIp = inet.hostAddress ?: ""
                    break
                }
            }
            for (route in linkProps.routes) {
                val gw = route.gateway
                if (route.isDefaultRoute && gw is Inet4Address && !gw.isLoopbackAddress) {
                    gatewayIp = gw.hostAddress ?: ""
                    break
                }
            }
            for (dns in linkProps.dnsServers) {
                if (dns is Inet4Address) {
                    dns.hostAddress?.let { dnsList.add(it) }
                }
            }
        }

        val dhcp = wm.dhcpInfo
        if (localIp.isBlank() && dhcp != null && dhcp.ipAddress != 0) {
            localIp = intToIp(dhcp.ipAddress)
        }
        if (gatewayIp.isBlank() && dhcp != null && dhcp.gateway != 0) {
            gatewayIp = intToIp(dhcp.gateway)
        }
        if (dnsList.isEmpty() && dhcp != null) {
            if (dhcp.dns1 != 0) dnsList.add(intToIp(dhcp.dns1))
            if (dhcp.dns2 != 0) dnsList.add(intToIp(dhcp.dns2))
        }

        if (localIp.isBlank()) localIp = "غير متاح"
        if (gatewayIp.isBlank()) gatewayIp = "192.168.1.1"
        val dnsDisplay = if (dnsList.isEmpty()) "تلقائي" else dnsList.joinToString(" , ")

        val rssi = wifiInfo?.rssi ?: -100
        val signalPct = WifiManager.calculateSignalLevel(rssi, 101).coerceIn(0, 100)

        return LocalNetworkSnapshot(
            isConnected = isConnected,
            ssid = cleanSsid,
            localIp = localIp,
            gatewayIp = gatewayIp,
            dnsServers = dnsDisplay,
            linkSpeedMbps = wifiInfo?.linkSpeed ?: 0,
            rssiDbm = rssi,
            signalPercent = signalPct,
            frequencyMhz = wifiInfo?.frequency ?: 0
        )
    }

    private fun intToIp(ip: Int): String {
        return String.format(
            Locale.US,
            "%d.%d.%d.%d",
            ip and 0xff,
            ip shr 8 and 0xff,
            ip shr 16 and 0xff,
            ip shr 24 and 0xff
        )
    }
}
