package org.tabula.remus;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.net.ConnectivityManager;
import android.net.LinkAddress;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Bundle;

import java.net.Inet4Address;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

public final class CallSmokeRunner extends Instrumentation {
    private boolean incoming;
    private TurnSettings turn;
    private Bundle arguments;

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        this.arguments = arguments;
        incoming = "incoming".equals(arguments.getString("role"));
        String turnAddress = arguments.getString("turn_address");
        if (turnAddress != null) {
            turn = new TurnSettings(turnAddress, Integer.parseInt(arguments.getString("turn_port")),
                arguments.getString("turn_user"), arguments.getString("turn_password"));
        }
        start();
    }

    @Override public void onStart() {
        if ("true".equals(arguments.getString("manual_contact_test"))) {
            String result = ManualContactSmoke.run(this);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("social_expiry_test"))) {
            String result = SocialUiSmoke.runExpiry(this);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if (arguments.getString("native_interop_port") != null) {
            String result = NativeInteropSmoke.run(getTargetContext(),
                Integer.parseInt(arguments.getString("native_interop_port")),
                "true".equals(arguments.getString("native_queued_message_test")),
                arguments.getString("native_relay_certificate"),
                "true".equals(arguments.getString("native_reverse_roles")));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if (arguments.getString("native_call_port") != null) {
            String result = NativeCallSmoke.run(this,
                Integer.parseInt(arguments.getString("native_call_port")), !incoming);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if (arguments.getString("external_peer") != null) {
            String result = NativeExternalPeerSmoke.run(getTargetContext(), arguments);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("social_ui_test"))) {
            String result = SocialUiSmoke.run(this);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("social_delivery_test"))) {
            String result = SocialDeliverySmoke.run(getTargetContext());
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("social_store_test"))) {
            String result = SocialStoreSmoke.run(getTargetContext());
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("live_delivery_legacy_test"))
                || "true".equals(arguments.getString("live_delivery_social_capability_test"))) {
            String result = LiveDeliveryLegacySmoke.run(getTargetContext(),
                "true".equals(arguments.getString("live_delivery_social_capability_test")));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("call_history_incoming_test"))) {
            String result = ConnectionUiSmoke.run(this, 14);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("call_history_lifecycle_test"))) {
            String result = ConnectionUiSmoke.run(this, 13);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("call_history_ui_test"))) {
            String result = CallHistoryUiSmoke.run(this);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("call_history_store_test"))) {
            String result = CallHistoryStoreSmoke.run(getTargetContext());
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("slate_state_test"))) {
            String result = SlateStateSmoke.run(this);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("slate_ui_test"))) {
            String result = SlateUiSmoke.run(this);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if (arguments.getString("invitation_web_host") != null) {
            String result = InvitationWebSmoke.run(getTargetContext(),
                arguments.getString("invitation_web_host"),
                Integer.parseInt(arguments.getString("invitation_web_relay_port")),
                Integer.parseInt(arguments.getString("invitation_web_port")),
                arguments.getString("invitation_web_certificate"));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if (arguments.getString("invitation_test_host") != null) {
            String result = InvitationTransportSmoke.run(getTargetContext(),
                arguments.getString("invitation_test_host"),
                Integer.parseInt(arguments.getString("invitation_test_port")),
                arguments.getString("invitation_test_certificate"));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if (arguments.getString("orbot_pair_role") != null) {
            String role = arguments.getString("orbot_pair_role");
            String result = "first".equals(role) || "second".equals(role)
                ? OrbotRelaySmoke.runPair(getTargetContext().getString(R.string.default_relay_host),
                    getTargetContext().getString(R.string.default_turn_address), "first".equals(role))
                : "FAIL: Invalid Orbot pair role";
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("orbot_relay_test"))) {
            String result = OrbotRelaySmoke.run(getTargetContext().getString(R.string.default_relay_host),
                getTargetContext().getString(R.string.default_turn_address));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("orbot_live_test"))) {
            String result = OrbotProxySmoke.runLive(getTargetContext().getString(R.string.default_relay_host));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("orbot_proxy_test"))) {
            String result = OrbotProxySmoke.run();
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if (arguments.getString("saved_answer_role") != null) {
            String result = SavedContactCallAnswerSmoke.run(this, arguments.getString("call_relay_host"),
                Integer.parseInt(arguments.getString("call_relay_port")), arguments.getString("call_relay_certificate"),
                arguments.getString("contact_alias"), "caller".equals(arguments.getString("saved_answer_role")));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if (arguments.getString("saved_alert_role") != null) {
            String result = SavedContactCallAlertSmoke.run(this, arguments.getString("call_relay_host"),
                Integer.parseInt(arguments.getString("call_relay_port")), arguments.getString("call_relay_certificate"),
                arguments.getString("contact_alias"), arguments.getString("call_id"),
                "caller".equals(arguments.getString("saved_alert_role")));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if (arguments.getString("transient_pair_role") != null) {
            String result = TransientCallPairSmoke.run(getTargetContext(), arguments.getString("call_relay_host"),
                Integer.parseInt(arguments.getString("call_relay_port")), arguments.getString("call_relay_certificate"),
                "caller".equals(arguments.getString("transient_pair_role")));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("connection_heartbeat_test"))) {
            String result = ConnectionHeartbeatSmoke.run(getTargetContext());
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("network_recovery_test"))) {
            String result = NetworkRecoverySmoke.run(this);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("background_live_call_test"))) {
            String result = ConnectionUiSmoke.run(this, 12);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("background_incoming_turn_test"))) {
            String result = TransientCallServiceSmoke.runNavigation(this, arguments.getString("call_relay_host"),
                Integer.parseInt(arguments.getString("call_relay_port")), arguments.getString("call_relay_certificate"), true);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("background_outgoing_media_test"))
                || "true".equals(arguments.getString("background_outgoing_turn_test"))
                || "true".equals(arguments.getString("background_outgoing_timeout_test"))
                || "true".equals(arguments.getString("background_outgoing_permission_test"))) {
            int mode = "true".equals(arguments.getString("background_outgoing_turn_test")) ? 4
                : "true".equals(arguments.getString("background_outgoing_media_test")) ? 1
                : "true".equals(arguments.getString("background_outgoing_permission_test")) ? 3 : 2;
            String result = TransientCallServiceSmoke.runCaller(this, arguments.getString("call_relay_host"),
                Integer.parseInt(arguments.getString("call_relay_port")), arguments.getString("call_relay_certificate"), mode);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("transient_call_recovery_test"))) {
            String result = TransientCallServiceSmoke.runRecovery(this, arguments.getString("call_relay_host"),
                Integer.parseInt(arguments.getString("call_relay_port")), arguments.getString("call_relay_certificate"));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("call_listening_preferences_test"))) {
            String result = CallListeningServiceSmoke.runPreferences(this);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("transient_call_navigation_test"))) {
            String result = TransientCallServiceSmoke.runNavigation(this, arguments.getString("call_relay_host"),
                Integer.parseInt(arguments.getString("call_relay_port")), arguments.getString("call_relay_certificate"));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("transient_call_offer_test"))) {
            String result = ConnectionUiSmoke.run(this, 11);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("transient_call_caller_test"))) {
            String result = TransientCallServiceSmoke.runCaller(this, arguments.getString("call_relay_host"),
                Integer.parseInt(arguments.getString("call_relay_port")), arguments.getString("call_relay_certificate"));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("transient_call_service_test"))) {
            String result = TransientCallServiceSmoke.run(this, arguments.getString("call_relay_host"),
                Integer.parseInt(arguments.getString("call_relay_port")), arguments.getString("call_relay_certificate"));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("transient_call_test"))) {
            String result = TransientCallSmoke.run(getTargetContext(), arguments.getString("call_relay_host"),
                Integer.parseInt(arguments.getString("call_relay_port")), arguments.getString("call_relay_certificate"));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("live_delivery_ui_test"))) {
            String result = ConnectionUiSmoke.run(this, 10);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("live_delivery_retry_test"))) {
            String result = LiveDeliveryRetrySmoke.run(getTargetContext());
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("live_delivery_test"))) {
            String result = LiveDeliverySmoke.run(getTargetContext());
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("delivery_pair_identity"))
                || "true".equals(arguments.getString("delivery_pair_setup"))
                || "true".equals(arguments.getString("delivery_pair_check"))) {
            boolean sender = "true".equals(arguments.getString("sender"));
            String result = "true".equals(arguments.getString("delivery_pair_identity"))
                ? DeliveryPairSmoke.identity(getTargetContext())
                : "true".equals(arguments.getString("delivery_pair_setup"))
                    ? DeliveryPairSmoke.configure(getTargetContext(), arguments.getString("peer"), sender)
                    : DeliveryPairSmoke.check(getTargetContext(), arguments.getString("peer"), sender);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("delivery_listener_restart_prepare"))) {
            String result = CallListeningServiceSmoke.prepareRestart(this);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("active_call_ui_test"))) {
            String result = ConnectionUiSmoke.run(this, 1);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("active_call_notification_test"))
                || "true".equals(arguments.getString("active_call_blocked_test"))
                || "true".equals(arguments.getString("active_call_denied_test"))
                || "true".equals(arguments.getString("active_call_mic_denied_test"))
                || "true".equals(arguments.getString("active_call_incoming_test"))
                || "true".equals(arguments.getString("active_call_incoming_background_test"))
                || "true".equals(arguments.getString("active_call_channel_changed_test"))
                || "true".equals(arguments.getString("active_call_peer_hangup_test"))) {
            int mode = "true".equals(arguments.getString("active_call_notification_test")) ? 2
                : "true".equals(arguments.getString("active_call_blocked_test")) ? 3
                : "true".equals(arguments.getString("active_call_denied_test")) ? 5
                : "true".equals(arguments.getString("active_call_mic_denied_test")) ? 7
                : "true".equals(arguments.getString("active_call_channel_changed_test")) ? 8
                : "true".equals(arguments.getString("active_call_incoming_background_test")) ? 9
                : "true".equals(arguments.getString("active_call_incoming_test")) ? 6 : 4;
            String result = ConnectionUiSmoke.run(this, mode);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("voice_transfer_test"))) {
            String result = VoiceCallTransferSmoke.run(this);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("connection_ui_test"))) {
            String result = ConnectionUiSmoke.run(this);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("call_listener_test"))
                || "true".equals(arguments.getString("delivery_listener_test"))) {
            String result = CallListeningServiceSmoke.run(this,
                "true".equals(arguments.getString("notification_denied")),
                "true".equals(arguments.getString("listener_timeout")),
                "true".equals(arguments.getString("listener_block_channel")),
                "true".equals(arguments.getString("delivery_listener_test")));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("call_navigation_test"))) {
            String result = CallNavigationSmoke.run(this);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("message_navigation_test"))) {
            String result = MessageNavigationSmoke.run(this);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("call_notification_delivery_test"))) {
            String result = CallNotificationDeliverySmoke.run(getTargetContext());
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("message_notification_delivery_test"))
                || "true".equals(arguments.getString("message_notification_denied_test"))
                || "true".equals(arguments.getString("message_notification_live_test"))) {
            String result = "true".equals(arguments.getString("message_notification_live_test"))
                ? MessageNotificationDeliverySmoke.runLive(getTargetContext(), arguments.getString("mailbox_host"),
                    Integer.parseInt(arguments.getString("mailbox_port")), arguments.getString("mailbox_certificate"))
                : MessageNotificationDeliverySmoke.run(getTargetContext(),
                    "true".equals(arguments.getString("message_notification_denied_test")));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("call_notification_test"))) {
            String result = CallNotificationSmoke.run(getTargetContext(),
                "true".equals(arguments.getString("notification_denied")));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("mailbox_live_test"))) {
            String result = MailboxSyncSmoke.runLive(getTargetContext(), arguments.getString("mailbox_host"),
                Integer.parseInt(arguments.getString("mailbox_port")), arguments.getString("mailbox_certificate"));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("call_restart_prepare"))
                || "true".equals(arguments.getString("call_restart_verify"))) {
            String result = "true".equals(arguments.getString("call_restart_prepare"))
                ? MailboxSyncSmoke.prepareCallRestart(getTargetContext())
                : MailboxSyncSmoke.verifyCallRestart(getTargetContext(),
                    Integer.parseInt(arguments.getString("previous_pid", "0")));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("mailbox_sync_test"))) {
            String result = MailboxSyncSmoke.run(getTargetContext());
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("conversation_ui_test"))) {
            String result = ConversationUiSmoke.run(this);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("conversation_store_test"))) {
            String result = ConversationStoreSmoke.run(getTargetContext());
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if ("true".equals(arguments.getString("identity_restore_test"))) {
            String result = IdentityWipeSmoke.run(getTargetContext());
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        String autoTurnHost = arguments.getString("auto_turn_host");
        if (autoTurnHost != null) {
            try (RemusConnection identity = new RemusConnection(new RemusConnection.Listener() {
                @Override public void onConnected() {}
                @Override public void onMessage(String text) {}
                @Override public void onError(String error) {}
                @Override public void onClosed() {}
            })) {
                ConnectivityManager manager = (ConnectivityManager) getTargetContext().getSystemService(Context.CONNECTIVITY_SERVICE);
                Network network = manager.getActiveNetwork();
                if (network == null) throw new java.io.IOException("No active network");
                turn = AutoRelayTransport.refreshTurn(network, identity, autoTurnHost,
                    Integer.parseInt(arguments.getString("auto_relay_port")),
                    arguments.getString("auto_turn_address"), Integer.parseInt(arguments.getString("auto_turn_port")));
            } catch (Exception error) {
                Bundle output = new Bundle();
                output.putString("result", "Automatic TURN enrollment failed: " + error);
                finish(Activity.RESULT_CANCELED, output);
                return;
            }
        }
        if ("true".equals(arguments.getString("app_ui"))) {
            String result = AppUiSmoke.run(this);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if (arguments.getString("cross_role") != null) {
            String result = CrossNetworkSmoke.run(this, arguments, turn);
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        if (arguments.getString("relay_host") != null) {
            String result = RelaySmoke.run(getTargetContext(), arguments.getString("relay_host"),
                Integer.parseInt(arguments.getString("relay_port")), arguments.getString("relay_certificate"),
                "true".equals(arguments.getString("auto_relay")));
            Bundle output = new Bundle();
            output.putString("result", result);
            finish(result.startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
            return;
        }
        CountDownLatch done = new CountDownLatch(1);
        AtomicReference<String> result = new AtomicReference<>();
        AtomicReference<VoiceCall> caller = new AtomicReference<>();
        AtomicReference<TestRemoteCall> receiver = new AtomicReference<>();
        AtomicInteger connected = new AtomicInteger();
        ConnectivityManager manager = (ConnectivityManager) getTargetContext().getSystemService(Context.CONNECTIVITY_SERVICE);
        String address = null;
        Network selectedNetwork = null;
        for (Network network : manager.getAllNetworks()) {
            NetworkCapabilities capabilities = manager.getNetworkCapabilities(network);
            LinkProperties properties = manager.getLinkProperties(network);
            if (capabilities == null || properties == null
                    || (turn == null && !capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI))
                    || (turn != null && !network.equals(manager.getActiveNetwork()))) continue;
            for (LinkAddress link : properties.getLinkAddresses()) {
                if (link.getAddress() instanceof Inet4Address && !link.getAddress().isLoopbackAddress()) {
                    address = link.getAddress().getHostAddress();
                    selectedNetwork = network;
                    break;
                }
            }
        }
        final String wifiAddress = address;
        final Network wifi = selectedNetwork;
        final NetworkCapabilities selected = wifi == null ? null : manager.getNetworkCapabilities(wifi);
        final boolean cellular = selected != null && selected.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR);
        if (wifiAddress == null) {
            result.set("No Wi-Fi IPv4 address");
            done.countDown();
        } else {
            runOnMainSync(() -> {
                try {
                    VoiceCall voice = new VoiceCall(getTargetContext(), wifi, wifiAddress, wifiAddress, turn, new VoiceCall.Listener() {
                        @Override public void onDescription(String type, String sdp) {
                            try {
                                if (type.equals("offer")) receiver.get().answer(sdp);
                                else receiver.get().receiveAnswer(sdp);
                            } catch (Exception error) {
                                result.set(error.toString());
                                done.countDown();
                            }
                        }
                        @Override public void onConnected() {
                            if (connected.incrementAndGet() == 2) {
                                result.set("PASS: both WebRTC peers connected");
                                done.countDown();
                            }
                        }
                        @Override public void onFailure(String error) { result.set("VoiceCall: " + error); done.countDown(); }
                    });
                    caller.set(voice);
                    TestRemoteCall peer = new TestRemoteCall(getTargetContext(), wifiAddress, turn, cellular, new TestRemoteCall.Listener() {
                        @Override public void onDescription(String type, String sdp) {
                            try {
                                if (type.equals("offer")) caller.get().answer(sdp);
                                else caller.get().receiveAnswer(sdp);
                            } catch (Exception error) {
                                result.set(error.toString());
                                done.countDown();
                            }
                        }
                        @Override public void onConnected() {
                            if (connected.incrementAndGet() == 2) {
                                result.set("PASS: both WebRTC peers connected");
                                done.countDown();
                            }
                        }
                        @Override public void onFailure(String error) { result.set("Remote: " + error); done.countDown(); }
                    });
                    receiver.set(peer);
                    if (incoming) peer.makeOffer();
                    else voice.makeOffer();
                } catch (Exception error) {
                    result.set(error.toString());
                    done.countDown();
                }
            });
        }
        try {
            if (!done.await(40, TimeUnit.SECONDS)) result.set("WebRTC offer timed out");
        } catch (InterruptedException error) {
            Thread.currentThread().interrupt();
            result.set("Test interrupted");
        }
        runOnMainSync(() -> {
            VoiceCall first = caller.get();
            TestRemoteCall second = receiver.get();
            if (first != null) {
                try {
                    first.close();
                } catch (java.io.IOException error) {
                    result.set(error.toString());
                }
            }
            if (second != null) second.close();
        });
        Bundle output = new Bundle();
        output.putString("result", result.get());
        finish(result.get() != null && result.get().startsWith("PASS:") ? Activity.RESULT_OK : Activity.RESULT_CANCELED, output);
    }
}
