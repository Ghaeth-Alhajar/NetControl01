package com.netmanager.app

import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.widget.LinearLayout
import android.widget.TextView
import androidx.core.content.ContextCompat
import androidx.recyclerview.widget.RecyclerView
import com.google.android.material.button.MaterialButton

class DeviceAdapter(
    private val onToggleBlock: (NetworkDevice) -> Unit,
    private val onConfigureSpeed: (NetworkDevice) -> Unit,
    private val onRenameDevice: (NetworkDevice) -> Unit
) : RecyclerView.Adapter<DeviceAdapter.DeviceViewHolder>() {

    private val items = mutableListOf<NetworkDevice>()

    fun submitList(newItems: List<NetworkDevice>) {
        items.clear()
        items.addAll(newItems)
        notifyDataSetChanged()
    }

    override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): DeviceViewHolder {
        val view = LayoutInflater.from(parent.context)
            .inflate(R.layout.item_device, parent, false)
        return DeviceViewHolder(view)
    }

    override fun onBindViewHolder(holder: DeviceViewHolder, position: Int) {
        holder.bind(items[position])
    }

    override fun getItemCount(): Int = items.size

    inner class DeviceViewHolder(itemView: View) : RecyclerView.ViewHolder(itemView) {
        private val tvName: TextView = itemView.findViewById(R.id.tvDeviceName)
        private val btnRename: MaterialButton = itemView.findViewById(R.id.btnRenameDevice)
        private val tvVendor: TextView = itemView.findViewById(R.id.tvDeviceVendor)
        private val tvLatency: TextView = itemView.findViewById(R.id.tvDeviceLatency)
        private val tvIpMac: TextView = itemView.findViewById(R.id.tvDeviceIpMac)
        private val tvServices: TextView = itemView.findViewById(R.id.tvDeviceServices)
        private val tvStatus: TextView = itemView.findViewById(R.id.tvDeviceStatus)
        private val layoutActions: LinearLayout = itemView.findViewById(R.id.layoutDeviceActions)
        private val btnBlock: MaterialButton = itemView.findViewById(R.id.btnBlockToggle)
        private val btnSpeed: MaterialButton = itemView.findViewById(R.id.btnSpeedLimit)

        fun bind(device: NetworkDevice) {
            val ctx = itemView.context
            tvName.text = device.displayName()
            tvVendor.text = device.vendor
            tvLatency.text = "استجابة: ${device.latencyMs} ms"
            tvIpMac.text = "IP: ${device.ip}   |   MAC: ${device.mac}"
            tvServices.text = "الخدمات النشطة: ${device.openServices}"
            tvStatus.text = device.statusText

            val statusColor = when {
                device.isGateway -> ContextCompat.getColor(ctx, R.color.secondary)
                device.isBlocked -> ContextCompat.getColor(ctx, R.color.danger)
                device.downloadLimitKbps > 0 || device.uploadLimitKbps > 0 ->
                    ContextCompat.getColor(ctx, R.color.warning)
                else -> ContextCompat.getColor(ctx, R.color.success)
            }
            tvStatus.setTextColor(statusColor)

            layoutActions.visibility = if (device.isGateway) View.GONE else View.VISIBLE

            if (device.isBlocked) {
                btnBlock.text = "إلغاء الفصل"
                btnBlock.setTextColor(ContextCompat.getColor(ctx, R.color.success))
            } else {
                btnBlock.text = "فصل الإنترنت"
                btnBlock.setTextColor(ContextCompat.getColor(ctx, R.color.danger))
            }

            btnRename.setOnClickListener { onRenameDevice(device) }
            btnBlock.setOnClickListener { onToggleBlock(device) }
            btnSpeed.setOnClickListener { onConfigureSpeed(device) }
        }
    }
}
