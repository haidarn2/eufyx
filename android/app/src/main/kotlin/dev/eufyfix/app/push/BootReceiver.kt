package dev.eufyfix.app.push

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** After an app update, ask for a fresh push token (Google may drop the old one) and give it to eufy. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == Intent.ACTION_MY_PACKAGE_REPLACED) Alerts.sync(context)
    }
}
