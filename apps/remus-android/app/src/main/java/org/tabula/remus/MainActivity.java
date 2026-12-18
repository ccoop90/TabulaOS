package org.tabula.remus;

import android.app.Activity;
import android.app.AlertDialog;
import android.annotation.SuppressLint;
import android.Manifest;
import android.content.BroadcastReceiver;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.ServiceConnection;
import android.content.pm.PackageManager;
import android.database.sqlite.SQLiteException;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.net.ConnectivityManager;
import android.net.LinkAddress;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Bundle;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.SystemClock;
import android.text.InputType;
import android.text.TextUtils;
import android.util.Log;
import android.view.Gravity;
import android.view.View;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.widget.Button;
import android.widget.EditText;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import com.google.zxing.BarcodeFormat;
import com.google.zxing.WriterException;
import com.google.zxing.common.BitMatrix;
import com.journeyapps.barcodescanner.BarcodeView;
import com.journeyapps.barcodescanner.CameraPreview;
import com.journeyapps.barcodescanner.DefaultDecoderFactory;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.IOException;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.security.GeneralSecurityException;
import java.security.ProviderException;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class MainActivity extends Activity {
    static volatile AutoRelayTransport.Connector automaticConnector = AutoRelayTransport::connect;
    private static final int BACKGROUND = Color.rgb(61, 61, 61);
    private static final int PANEL = Color.rgb(32, 33, 36);
    private static final int HOVER = Color.rgb(80, 80, 80);
    private static final int CAMERA_REQUEST = 1;
    private static final int MICROPHONE_REQUEST = 2;
    private static final int DELIVERY_NOTIFICATION_REQUEST = 3;
    private static final int DEFAULT_DELIVERY_NOTIFICATION_REQUEST = 4;
    private static final int CALL_LISTENING_NOTIFICATION_REQUEST = 5;
    static final String DELIVERY_NOTIFICATION_ASKED = "backgroundNotificationPermissionAsked";
    private static final long CALL_TIMEOUT_MS = 45_000;
    private static final ExecutorService historyWorker = ConversationStore.HISTORY_WORKER;
    private final ExecutorService networkWorker = Executors.newSingleThreadExecutor();
    private final ExecutorService sender = Executors.newSingleThreadExecutor();
    private final ExecutorService connectionCloser = Executors.newSingleThreadExecutor();
    private final ArrayDeque<String> messages = new ArrayDeque<>();
    private final Handler main = new Handler(Looper.getMainLooper());
    private RemusConnection connection;
    private RemusConnection.Listener connectionEvents;
    private Object connectionToken;
    private ActiveCallService activeCallService;
    private boolean activeCallBound;
    private boolean activeCallBindingPending;
    private Intent pendingNotification;
    private String pendingServiceCall;
    private boolean startingOutgoingCall;
    private long generation;
    private TextView status;
    private String ownKey = "";
    private TextView address;
    private TextView transcript;
    private TextView historyWarning;
    private TextView deliveryWarning;
    private Button olderMessages;
    private Button latestMessages;
    private long oldestMessage;
    private boolean sending;
    private long historyBefore = Long.MAX_VALUE;
    private boolean viewingOlderHistory;
    private long historyExpiryRequest;
    private String peerKey = "";
    private EditText peerAddress;
    private EditText port;
    private EditText message;
    private EditText relayHost;
    private EditText relayPort;
    private EditText relayRoom;
    private EditText turnAddress;
    private EditText turnPort;
    private EditText turnUser;
    private EditText turnPassword;
    private Button listen;
    private Button connect;
    private Button send;
    private Button scan;
    private Button showQr;
    private Button relayListen;
    private Button relayConnect;
    private AlertDialog scannerDialog;
    private AlertDialog incomingCallDialog;
    AlertDialog qrDialog;
    AlertDialog contactDialog;
    AlertDialog deliveryDialog;
    private TextView callStatus;
    private Button callButton;
    private Button acceptCall;
    private Button declineCall;
    private Button hangupCall;
    private Button muteCall;
    private Button speakerCall;
    private VoiceCall voiceCall;
    private CallSignal incomingOffer;
    private String callId;
    private boolean outgoingCall;
    private boolean waitingForMicrophone;
    private boolean preparingCall;
    private boolean microphoneGrantedPending;
    private boolean callConnected;
    private boolean muted;
    private boolean speaker;
    private boolean resumed;
    private Wifi callWifi;
    private Network callNetwork;
    private TurnSettings callTurn;
    private boolean relayMode;
    private boolean automaticRelay;
    private boolean automaticConnecting;
    private long automaticRetryAt = -1;
    private long automaticRetryGeneration;
    private String automaticRetryPeer;
    private final Runnable automaticRetry = this::retryAutomaticConnection;
    private boolean pendingContactCall;
    private String pendingIncomingCall;
    private String ignoredIncomingCall;
    private long pendingIncomingExpires;
    private boolean validatingIncomingOffer;
    private long callAlertRequest;
    private String openingCallPeer;
    private String openingCallId;
    private long contactsRevision;
    private LinearLayout chatsPanel;
    private LinearLayout messagesPanel;
    private LinearLayout callsPanel;
    private LinearLayout contactsPanel;
    private LinearLayout settingsPanel;
    private LinearLayout contactsList;
    private LinearLayout chatsList;
    private Button chatsTab;
    private Button callsTab;
    private Button contactsTab;
    private Button settingsTab;
    private ScrollView contentScroll;
    private TextView selectedContact;
    private JSONObject appData;
    private Button deliveryToggle;
    private TextView deliveryStatus;
    private Button callListeningToggle;
    private TextView callListeningStatus;
    private boolean scanningSetup;
    private final ActiveCallService.Observer activeCallObserver = new ActiveCallService.Observer() {
        @Override public void onCallStateChanged() {
            if (activeCallService != null && activeCallService.hasCall()
                    && activeCallService.connection() != connection) restoreActiveCall();
            else showActiveCallState();
            updateSendEnabled();
        }
        @Override public void onCallEnded(String reason) {
            startingOutgoingCall = false;
            pendingContactCall = false;
            preparingCall = false;
            ActiveCallService service = activeCallService;
            if (service != null && service.connection() == connection) {
                try {
                    service.releaseConnection(connectionEvents);
                } catch (IllegalStateException error) {
                    Log.w("TabulaRemus", "Could not return call connection", error);
                    connection = null;
                }
            }
            callId = null;
            incomingOffer = null;
            callConnected = false;
            callStatus.setText(reason);
            updateSendEnabled();
            updateCallButtons();
            long current = generation;
            String peer = peerKey;
            main.post(() -> {
                if (generation == current && automaticRelay && contactAlias(peer) != null
                        && (connection == null || !connection.isConnected())) {
                    scheduleAutomaticRetry(current, peer);
                }
            });
        }
        @Override public void onMessageSaved() {
            if (peerKey.equalsIgnoreCase(activeCallService.peer())) {
                loadHistory(peerKey, generation, Long.MAX_VALUE, false);
            }
        }
        @Override public void onHistoryError() { historyWarning.setText(R.string.history_save_failed); }
    };
    private final ServiceConnection activeCallBinding = new ServiceConnection() {
        @Override public void onServiceConnected(ComponentName name, IBinder binder) {
            activeCallBindingPending = false;
            Intent notification = pendingNotification;
            pendingNotification = null;
            activeCallService = ((ActiveCallService.LocalBinder) binder).service();
            if (resumed) activeCallService.setObserver(activeCallObserver);
            if (startingOutgoingCall) {
                ActiveCallService service = activeCallService;
                service.whenReady(() -> {
                    if (service != activeCallService || isDestroyed()) return;
                    if (service.hasCall()) restoreActiveCall();
                    else endCall(false, service.endedReason() == null
                        ? getString(R.string.call_could_not_connect) : service.endedReason());
                });
            } else if (pendingServiceCall != null) {
                startServiceWhenReady();
            } else if (activeCallService.hasCall()) {
                restoreActiveCall();
            }
            if (notification != null) {
                pendingNotification = notification;
                openPendingNotification();
            }
        }
        @Override public void onServiceDisconnected(ComponentName name) {
            activeCallBindingPending = false;
            pendingNotification = null;
            String reason = activeCallService == null ? null : activeCallService.endedReason();
            activeCallService = null;
            activeCallBound = false;
            pendingServiceCall = null;
            if (callId != null) {
                endCall(false, reason == null ? getString(R.string.call_connection_lost) : reason);
            }
        }
    };
    private final BroadcastReceiver callEndedReceiver = new BroadcastReceiver() {
        @Override public void onReceive(Context context, Intent intent) {
            if (BackgroundDeliveryListener.ACTION_HISTORY_CHANGED.equals(intent.getAction())) {
                String peer = intent.getStringExtra(BackgroundDeliveryListener.EXTRA_PEER);
                if (peer != null && peer.equalsIgnoreCase(peerKey)) {
                    loadHistory(peerKey, generation, historyBefore, viewingOlderHistory);
                }
                if (chatsPanel.getVisibility() == View.VISIBLE && appData != null) refreshChats();
                return;
            }
            if (!CallListeningService.ACTION_CALL_ENDED.equals(intent.getAction())) return;
            String peer = intent.getStringExtra(CallNotifications.EXTRA_PEER);
            byte[] id = intent.getByteArrayExtra(CallNotifications.EXTRA_CALL_ID);
            if (peer == null || id == null || id.length != 16) return;
            String ended = ConversationStore.hex(id);
            if (peer.equalsIgnoreCase(openingCallPeer) && ended.equals(openingCallId)) {
                invalidateCallAlertRequest();
                status.setText(R.string.call_alert_unavailable);
            }
            if (!peer.equalsIgnoreCase(peerKey)) return;
            if (ended.equals(pendingIncomingCall)) {
                ignorePendingIncomingCall();
                callStatus.setText(R.string.call_peer_ended);
                updateCallButtons();
            } else if (!outgoingCall && !callConnected && ended.equals(callId)) {
                endCall(false, getString(R.string.call_peer_ended));
            }
        }
    };

    @Override
    public void onCreate(Bundle state) {
        super.onCreate(state);
        getWindow().setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE);
        getWindow().setStatusBarColor(PANEL);
        getWindow().setNavigationBarColor(PANEL);
        buildInterface();
        resetConnection();
        loadAppData();
        registerCallEvents();
        activeCallBound = bindService(new Intent(this, ActiveCallService.class), activeCallBinding,
            Context.BIND_AUTO_CREATE);
        activeCallBindingPending = activeCallBound;
        openCallNotification(getIntent());
        openMessageNotification(getIntent());
    }

    @SuppressLint("UnspecifiedRegisterReceiverFlag")
    private void registerCallEvents() {
        IntentFilter callEvents = new IntentFilter(CallListeningService.ACTION_CALL_ENDED);
        callEvents.addAction(BackgroundDeliveryListener.ACTION_HISTORY_CHANGED);
        if (Build.VERSION.SDK_INT >= 33) {
            registerReceiver(callEndedReceiver, callEvents, CallListeningService.EVENT_PERMISSION, null,
                Context.RECEIVER_NOT_EXPORTED);
        } else {
            // Older Android versions enforce the signature permission instead of receiver flags.
            registerReceiver(callEndedReceiver, callEvents, CallListeningService.EVENT_PERMISSION, null);
        }
    }

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        openCallNotification(intent);
        openMessageNotification(intent);
    }

    private void openMessageNotification(Intent intent) {
        if (intent == null || !MessageNotifications.ACTION_OPEN_MESSAGE.equals(intent.getAction())) return;
        if (activeCallBindingPending || !resumed) {
            invalidateCallAlertRequest();
            pendingNotification = intent;
            return;
        }
        intent.setAction(null);
        String peer = intent.getStringExtra(MessageNotifications.EXTRA_PEER);
        long messageId = intent.getLongExtra(MessageNotifications.EXTRA_MESSAGE_ID, -1);
        try {
            ConversationStore.peerBytes(peer);
            if (messageId <= 0 || contactAlias(peer) == null) throw new IOException("Invalid message alert");
        } catch (IOException error) {
            Log.w("TabulaRemus", "Invalid incoming message alert", error);
            status.setText(R.string.message_alert_unavailable);
            return;
        }
        invalidateCallAlertRequest();
        long request = callAlertRequest;
        historyWorker.execute(() -> {
            try (ConversationStore store = new ConversationStore(this)) {
                boolean valid = store.hasIncomingMessage(peer, messageId);
                runOnUiThread(() -> {
                    if (request != callAlertRequest || isFinishing() || isDestroyed()) return;
                    String alias = contactAlias(peer);
                    if (!valid || alias == null) {
                        status.setText(R.string.message_alert_unavailable);
                        return;
                    }
                    if (pendingContactCall || pendingIncomingCall != null) {
                        status.setText(R.string.message_alert_call_active);
                        return;
                    }
                    boolean activeCall = callId != null
                        || (activeCallService != null && activeCallService.hasCall());
                    if (activeCall) {
                        if (!peer.equalsIgnoreCase(peerKey) || connection == null) {
                            status.setText(R.string.message_alert_call_active);
                            return;
                        }
                        showPanel(messagesPanel);
                        loadHistory(peerKey, generation, Long.MAX_VALUE, false);
                    } else {
                        selectContact(alias, peer, false);
                    }
                });
            } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException
                    | IllegalStateException error) {
                Log.e("TabulaRemus", "Could not open incoming message", error);
                runOnUiThread(() -> {
                    if (request == callAlertRequest && !isFinishing() && !isDestroyed()) {
                        status.setText(R.string.message_alert_unavailable);
                    }
                });
            }
        });
    }

    private String contactAlias(String peer) {
        JSONArray contacts = appData == null ? null : appData.optJSONArray("contacts");
        if (contacts == null) return null;
        for (int i = 0; i < contacts.length(); i++) {
            JSONObject contact = contacts.optJSONObject(i);
            if (contact != null && peer.equalsIgnoreCase(contact.optString("key"))) {
                String alias = contact.optString("alias", "");
                return alias.trim().isEmpty() ? null : alias;
            }
        }
        return null;
    }

    private void openCallNotification(Intent intent) {
        if (intent == null || !CallNotifications.ACTION_OPEN_CALL.equals(intent.getAction())) return;
        if (activeCallBindingPending || !resumed) {
            invalidateCallAlertRequest();
            pendingNotification = intent;
            return;
        }
        intent.setAction(null);
        String peer = intent.getStringExtra(CallNotifications.EXTRA_PEER);
        byte[] id = intent.getByteArrayExtra(CallNotifications.EXTRA_CALL_ID);
        final String alias;
        try {
            ConversationStore.peerBytes(peer);
            if (id == null || id.length != 16 || appData == null) throw new IOException("Invalid call alert");
            JSONArray contacts = appData.optJSONArray("contacts");
            String found = null;
            if (contacts != null) {
                for (int i = 0; i < contacts.length(); i++) {
                    JSONObject contact = contacts.getJSONObject(i);
                    if (peer.equalsIgnoreCase(contact.getString("key"))) found = contact.getString("alias");
                }
            }
            if (found == null) throw new IOException("Unknown call contact");
            alias = found;
        } catch (IOException | JSONException error) {
            Log.w("TabulaRemus", "Invalid incoming call alert", error);
            status.setText(R.string.call_alert_unavailable);
            return;
        }
        invalidateCallAlertRequest();
        long request = callAlertRequest;
        openingCallPeer = peer;
        openingCallId = ConversationStore.hex(id);
        historyWorker.execute(() -> {
            try (ConversationStore store = new ConversationStore(this)) {
                ConversationStore.CallAlert alert = store.activeCall(peer, id, System.currentTimeMillis());
                runOnUiThread(() -> {
                    if (request != callAlertRequest || isFinishing() || isDestroyed()) return;
                    if (alert == null || alert.expires <= System.currentTimeMillis()
                            || callId != null || pendingContactCall
                            || (activeCallService != null && activeCallService.hasCall())) {
                        invalidateCallAlertRequest();
                        status.setText(R.string.call_alert_unavailable);
                        return;
                    }
                    selectContact(alias, peer, false);
                    if (connection == null) return;
                    showPanel(callsPanel);
                    if (!connection.isConnected() && !automaticConnecting) {
                        callStatus.setText(R.string.call_could_not_connect);
                        return;
                    }
                    pendingIncomingCall = ConversationStore.hex(id);
                    ignoredIncomingCall = null;
                    pendingIncomingExpires = alert.expires;
                    callStatus.setText(R.string.call_alert_connecting);
                    updateCallButtons();
                    String expected = pendingIncomingCall;
                    main.postDelayed(() -> {
                        if (expected.equals(pendingIncomingCall)) {
                            ignorePendingIncomingCall();
                            callStatus.setText(R.string.call_timeout);
                            updateCallButtons();
                        }
                    }, Math.max(0, alert.expires - System.currentTimeMillis()));
                });
            } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException error) {
                Log.e("TabulaRemus", "Could not open incoming call", error);
                runOnUiThread(() -> {
                    if (request == callAlertRequest && !isFinishing() && !isDestroyed()) {
                        invalidateCallAlertRequest();
                        status.setText(R.string.call_alert_unavailable);
                    }
                });
            }
        });
    }

    private void invalidateCallAlertRequest() {
        callAlertRequest++;
        openingCallPeer = null;
        openingCallId = null;
        pendingNotification = null;
    }

    private void openPendingNotification() {
        if (activeCallBindingPending || !resumed || pendingNotification == null) return;
        Intent notification = pendingNotification;
        pendingNotification = null;
        openCallNotification(notification);
        openMessageNotification(notification);
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    private TextView label(String text, int size) {
        TextView view = new TextView(this);
        view.setText(text);
        view.setTextColor(Color.WHITE);
        view.setTextSize(size);
        view.setPadding(0, dp(7), 0, dp(7));
        return view;
    }

    private Button button(String text) {
        Button view = new Button(this);
        view.setText(text);
        view.setTextColor(Color.WHITE);
        view.setAllCaps(false);
        GradientDrawable background = new GradientDrawable();
        background.setColor(HOVER);
        background.setCornerRadius(0);
        view.setBackground(background);
        view.setMinHeight(dp(48));
        return view;
    }

    private EditText field(String hint, int inputType) {
        EditText view = new EditText(this);
        view.setSingleLine(true);
        view.setTextColor(Color.WHITE);
        view.setHintTextColor(Color.LTGRAY);
        view.setHint(hint);
        view.setTextSize(15);
        view.setInputType(inputType);
        return view;
    }

    private void buildInterface() {
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(BACKGROUND);
        root.setPadding(dp(20), dp(12), dp(20), dp(20));
        root.setOnApplyWindowInsetsListener((view, insets) -> {
            view.setPadding(dp(20) + insets.getSystemWindowInsetLeft(),
                dp(12) + insets.getSystemWindowInsetTop(),
                dp(20) + insets.getSystemWindowInsetRight(),
                dp(20) + insets.getSystemWindowInsetBottom());
            return insets;
        });
        setContentView(root);

        LinearLayout header = new LinearLayout(this);
        header.setGravity(Gravity.CENTER_VERTICAL);
        TextView title = label(getString(R.string.title), 22);
        title.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        header.addView(title, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1));
        root.addView(header);
        status = label(getString(R.string.starting), 12);
        status.setTextColor(Color.LTGRAY);
        root.addView(status);
        selectedContact = label(getString(R.string.no_contact_selected), 14);
        root.addView(selectedContact);
        contentScroll = new ScrollView(this);
        contentScroll.setFillViewport(true);
        root.addView(contentScroll, new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, 0, 1));
        LinearLayout content = panel();
        contentScroll.addView(content);
        chatsPanel = panel();
        messagesPanel = panel();
        callsPanel = panel();
        contactsPanel = panel();
        settingsPanel = panel();
        content.addView(chatsPanel);
        content.addView(messagesPanel);
        content.addView(callsPanel);
        content.addView(contactsPanel);
        content.addView(settingsPanel);
        LinearLayout tabs = new LinearLayout(this);
        chatsTab = button(getString(R.string.messages_tab));
        contactsTab = button(getString(R.string.contacts_tab));
        callsTab = button(getString(R.string.calls_tab));
        settingsTab = button(getString(R.string.settings));
        for (Button tab : new Button[]{chatsTab, contactsTab, callsTab, settingsTab}) {
            tab.setTextSize(12);
            tab.setPadding(0, 0, 0, 0);
            tabs.addView(tab, new LinearLayout.LayoutParams(0, dp(52), 1));
        }
        root.addView(tabs);
        chatsTab.setOnClickListener(v -> showPanel(chatsPanel));
        callsTab.setOnClickListener(v -> showPanel(callsPanel));
        contactsTab.setOnClickListener(v -> showPanel(contactsPanel));
        settingsTab.setOnClickListener(v -> showPanel(settingsPanel));

        chatsList = panel();
        chatsPanel.addView(chatsList);

        address = label("", 14);
        Button setupScan = button(getString(R.string.scan_setup));
        setupScan.setOnClickListener(v -> { scanningSetup = true; requestScan(); });
        settingsPanel.addView(label(getString(R.string.warning), 14));
        deliveryStatus = label(getString(R.string.delivery_disabled), 13);
        settingsPanel.addView(deliveryStatus);
        deliveryToggle = button(getString(R.string.delivery_enable));
        deliveryToggle.setOnClickListener(v -> toggleDelivery());
        settingsPanel.addView(deliveryToggle);
        callListeningStatus = label("", 13);
        settingsPanel.addView(callListeningStatus);
        callListeningToggle = button(getString(R.string.call_listening_enable));
        callListeningToggle.setOnClickListener(v -> toggleCallListening());
        settingsPanel.addView(callListeningToggle);
        Button advanced = button(getString(R.string.show_advanced));
        settingsPanel.addView(advanced);
        LinearLayout advancedPanel = panel();
        advancedPanel.setVisibility(View.GONE);
        advanced.setOnClickListener(v -> {
            boolean show = advancedPanel.getVisibility() != View.VISIBLE;
            advancedPanel.setVisibility(show ? View.VISIBLE : View.GONE);
            advanced.setText(show ? R.string.hide_advanced : R.string.show_advanced);
        });
        settingsPanel.addView(advancedPanel);
        advancedPanel.addView(setupScan);
        advancedPanel.addView(address);
        showQr = button(getString(R.string.show_qr));
        showQr.setOnClickListener(v -> showKeyQr());
        advancedPanel.addView(showQr);
        Button invite = button(getString(R.string.invite_contact));
        invite.setOnClickListener(v -> showInviteQr());
        scan = button(getString(R.string.scan_contact));
        scan.setOnClickListener(v -> { scanningSetup = false; requestScan(); });
        LinearLayout contactActions = new LinearLayout(this);
        scan.setTextSize(13);
        invite.setTextSize(13);
        contactActions.addView(scan, new LinearLayout.LayoutParams(0, dp(48), 1));
        contactActions.addView(invite, new LinearLayout.LayoutParams(0, dp(48), 1));
        contactsPanel.addView(contactActions);
        contactsList = panel();
        contactsPanel.addView(contactsList);
        advancedPanel.addView(label(getString(R.string.direct_settings), 14));
        peerAddress = field(getString(R.string.peer_address_hint), InputType.TYPE_CLASS_PHONE);
        advancedPanel.addView(peerAddress);
        port = field(getString(R.string.port_hint), InputType.TYPE_CLASS_NUMBER);
        port.setText(R.string.default_port);
        advancedPanel.addView(port);

        LinearLayout actions = new LinearLayout(this);
        actions.setGravity(Gravity.CENTER);
        listen = button(getString(R.string.listen));
        connect = button(getString(R.string.connect));
        actions.addView(listen, new LinearLayout.LayoutParams(0, dp(48), 1));
        actions.addView(connect, new LinearLayout.LayoutParams(0, dp(48), 1));
        advancedPanel.addView(actions);
        listen.setOnClickListener(v -> open(false));
        connect.setOnClickListener(v -> open(true));

        Button reset = button(getString(R.string.reset));
        reset.setOnClickListener(v -> resetConnection());
        advancedPanel.addView(reset);

        LinearLayout relayPanel = new LinearLayout(this);
        relayPanel.setOrientation(LinearLayout.VERTICAL);
        relayPanel.addView(label(getString(R.string.internet_section), 13));
        relayHost = field(getString(R.string.relay_host), InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        relayHost.setText(R.string.default_relay_host);
        relayPanel.addView(relayHost);
        relayPort = field(getString(R.string.relay_port), InputType.TYPE_CLASS_NUMBER);
        relayPort.setText("41415");
        relayPanel.addView(relayPort);
        relayRoom = field(getString(R.string.relay_room), InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        relayRoom.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        relayRoom.setImeOptions(EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING);
        relayPanel.addView(relayRoom);
        turnAddress = field(getString(R.string.turn_address), InputType.TYPE_CLASS_PHONE);
        turnAddress.setText(R.string.default_turn_address);
        relayPanel.addView(turnAddress);
        turnPort = field(getString(R.string.turn_port), InputType.TYPE_CLASS_NUMBER);
        turnPort.setText("3478");
        relayPanel.addView(turnPort);
        turnUser = field(getString(R.string.turn_user), InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        relayPanel.addView(turnUser);
        turnPassword = field(getString(R.string.turn_password), InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        turnPassword.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        relayPanel.addView(turnPassword);
        LinearLayout relayActions = new LinearLayout(this);
        relayListen = button(getString(R.string.relay_listen));
        relayConnect = button(getString(R.string.relay_connect));
        relayActions.addView(relayListen, new LinearLayout.LayoutParams(0, dp(48), 1));
        relayActions.addView(relayConnect, new LinearLayout.LayoutParams(0, dp(48), 1));
        relayPanel.addView(relayActions);
        relayListen.setOnClickListener(v -> openRelay(false));
        relayConnect.setOnClickListener(v -> openRelay(true));
        Button saveSettings = button(getString(R.string.save_settings));
        saveSettings.setOnClickListener(v -> saveManualSettings());
        relayPanel.addView(saveSettings);
        advancedPanel.addView(relayPanel);

        messagesPanel.addView(label(getString(R.string.messages), 13));
        messagesPanel.addView(label(getString(R.string.messages_temporary), 13));
        deliveryWarning = label(getString(R.string.delivery_default_warning), 13);
        messagesPanel.addView(deliveryWarning);
        historyWarning = label("", 13);
        messagesPanel.addView(historyWarning);
        olderMessages = button(getString(R.string.older_messages));
        olderMessages.setEnabled(false);
        olderMessages.setOnClickListener(v -> loadHistory(peerKey, generation, oldestMessage, true));
        messagesPanel.addView(olderMessages);
        latestMessages = button(getString(R.string.latest_messages));
        latestMessages.setEnabled(false);
        latestMessages.setOnClickListener(v -> loadHistory(peerKey, generation, Long.MAX_VALUE, false));
        messagesPanel.addView(latestMessages);
        transcript = label(getString(R.string.no_messages), 15);
        messagesPanel.addView(transcript);
        message = field(getString(R.string.message_hint), InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
        message.setImeOptions(EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING);
        message.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        messagesPanel.addView(message);
        send = button(getString(R.string.send));
        send.setEnabled(false);
        send.setOnClickListener(v -> sendMessage());
        messagesPanel.addView(send);

        callsPanel.addView(label(getString(R.string.calls), 13));
        callsPanel.addView(label(getString(R.string.calls_warning), 13));
        callStatus = label(getString(R.string.call_idle), 14);
        callsPanel.addView(callStatus);
        callButton = button(getString(R.string.call_start));
        callButton.setOnClickListener(v -> {
            if (connection != null && connection.isConnected()) {
                requestCall();
            } else {
                String alias = contactAlias(peerKey);
                if (alias != null) selectContact(alias, peerKey, true);
            }
        });
        callsPanel.addView(callButton);
        acceptCall = button(getString(R.string.call_accept));
        acceptCall.setOnClickListener(v -> requestMicrophone(false));
        callsPanel.addView(acceptCall);
        declineCall = button(getString(R.string.call_decline));
        declineCall.setOnClickListener(v -> endCall(true, getString(R.string.call_declined)));
        callsPanel.addView(declineCall);
        hangupCall = button(getString(R.string.call_hangup));
        hangupCall.setOnClickListener(v -> {
            endCall(true, getString(R.string.call_ended));
        });
        callsPanel.addView(hangupCall);
        muteCall = button(getString(R.string.call_mute));
        muteCall.setOnClickListener(v -> {
            muted = !muted;
            if (activeCallService != null && activeCallService.hasCall()) activeCallService.setMuted(muted);
            else if (voiceCall != null) voiceCall.setMuted(muted);
            muteCall.setText(muted ? R.string.call_unmute : R.string.call_mute);
        });
        callsPanel.addView(muteCall);
        speakerCall = button(getString(R.string.call_speaker));
        speakerCall.setOnClickListener(v -> {
            speaker = !speaker;
            if (activeCallService != null && activeCallService.hasCall()) activeCallService.setSpeaker(speaker);
            else if (voiceCall != null) voiceCall.setSpeaker(speaker);
            speakerCall.setText(speaker ? R.string.call_earpiece : R.string.call_speaker);
        });
        callsPanel.addView(speakerCall);
        showPanel(contactsPanel);
        updateCallButtons();
    }

    private LinearLayout panel() {
        LinearLayout panel = new LinearLayout(this);
        panel.setOrientation(LinearLayout.VERTICAL);
        return panel;
    }

    private void showPanel(LinearLayout selected) {
        invalidateCallAlertRequest();
        if (selected != callsPanel && pendingIncomingCall != null) {
            ignorePendingIncomingCall();
            callStatus.setText(R.string.call_cancelled);
            updateCallButtons();
        }
        chatsPanel.setVisibility(selected == chatsPanel ? View.VISIBLE : View.GONE);
        messagesPanel.setVisibility(selected == messagesPanel ? View.VISIBLE : View.GONE);
        callsPanel.setVisibility(selected == callsPanel ? View.VISIBLE : View.GONE);
        contactsPanel.setVisibility(selected == contactsPanel ? View.VISIBLE : View.GONE);
        settingsPanel.setVisibility(selected == settingsPanel ? View.VISIBLE : View.GONE);
        selectedContact.setVisibility(selected == messagesPanel || selected == callsPanel ? View.VISIBLE : View.GONE);
        updateTab(chatsTab, selected == chatsPanel || selected == messagesPanel);
        updateTab(contactsTab, selected == contactsPanel);
        updateTab(callsTab, selected == callsPanel);
        updateTab(settingsTab, selected == settingsPanel);
        if (selected == chatsPanel && appData != null) refreshChats();
        contentScroll.scrollTo(0, 0);
    }

    private void updateTab(Button tab, boolean selected) {
        tab.setSelected(selected);
        tab.setTypeface(Typeface.DEFAULT, selected ? Typeface.BOLD : Typeface.NORMAL);
        tab.setBackgroundColor(selected ? HOVER : PANEL);
    }

    private void loadAppData() {
        try {
            appData = new AppStore(this).load();
            if (appData.has(CallListeningService.DELIVERY_ENABLED)) {
                appData.getBoolean(CallListeningService.DELIVERY_ENABLED);
            }
            if (appData.has(CallListeningService.CALLS_WITHOUT_MESSAGES)) {
                appData.getBoolean(CallListeningService.CALLS_WITHOUT_MESSAGES);
            }
            if (appData.has("setup")) applySetup(SetupQr.decode(appData.getString("setup")));
            JSONArray contacts = appData.has("contacts") ? appData.getJSONArray("contacts") : new JSONArray();
            for (int i = 0; i < contacts.length(); i++) {
                JSONObject contact = contacts.getJSONObject(i);
                if (contact.getString("alias").trim().isEmpty()) throw new JSONException("Empty contact alias");
                parseKey(contact.getString("key"));
            }
            refreshContacts();
            updateDeliveryControls();
        } catch (IOException | GeneralSecurityException | JSONException | IllegalArgumentException | ProviderException error) {
            appData = null;
            Log.e("TabulaRemus", "Could not load settings and contacts", error);
            status.setText(R.string.settings_load_failed);
        }
    }

    private void applySetup(SetupQr setup) {
        relayHost.setText(setup.host);
        relayPort.setText(Integer.toString(setup.relayPort));
        relayRoom.setText(setup.room);
        turnAddress.setText(setup.address);
        turnPort.setText(Integer.toString(setup.turnPort));
        turnUser.setText(setup.user);
        turnPassword.setText(setup.password);
    }

    private boolean saveData(JSONObject updated) {
        if (appData == null) {
            status.setText(R.string.settings_load_failed);
            return false;
        }
        try {
            new AppStore(this).save(updated);
            appData = updated;
            return true;
        } catch (IOException | GeneralSecurityException | ProviderException error) {
            Log.e("TabulaRemus", "Could not save settings and contacts", error);
            status.setText(R.string.settings_save_failed);
            return false;
        }
    }

    private boolean deliveryEnabled() {
        return appData != null && appData.optBoolean(CallListeningService.DELIVERY_ENABLED, true);
    }

    private boolean callsWithoutMessages() {
        return appData != null && appData.optBoolean(CallListeningService.CALLS_WITHOUT_MESSAGES, false);
    }

    private void updateDeliveryControls() {
        boolean enabled = deliveryEnabled();
        deliveryToggle.setText(enabled ? R.string.delivery_disable : R.string.delivery_enable);
        deliveryStatus.setText(enabled ? R.string.delivery_enabled : R.string.delivery_disabled);
        callListeningToggle.setText(callsWithoutMessages()
            ? R.string.call_listening_disable : R.string.call_listening_enable);
        callListeningStatus.setText(callsWithoutMessages()
            ? R.string.call_listening_enabled : R.string.call_listening_disabled);
        deliveryWarning.setVisibility(enabled ? View.VISIBLE : View.GONE);
        updateSendEnabled();
    }

    private void toggleDelivery() {
        if (appData == null) {
            status.setText(R.string.settings_load_failed);
            return;
        }
        if (deliveryEnabled()) {
            try {
                JSONObject updated = new JSONObject(appData.toString());
                updated.put(CallListeningService.DELIVERY_ENABLED, false);
                if (saveData(updated)) {
                    updateDeliveryControls();
                    if (callsWithoutMessages()) {
                        if (resumed) startDelivery();
                    } else {
                        stopService(new Intent(this, CallListeningService.class));
                    }
                }
            } catch (JSONException error) {
                Log.e("TabulaRemus", "Could not disable background delivery", error);
                status.setText(R.string.settings_save_failed);
            }
            return;
        }
        deliveryDialog = new AlertDialog.Builder(this)
            .setTitle(R.string.delivery_consent_title)
            .setMessage(R.string.delivery_consent_message)
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(R.string.delivery_enable, (dialog, which) -> {
                if (Build.VERSION.SDK_INT >= 33
                        && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                    requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS}, DELIVERY_NOTIFICATION_REQUEST);
                } else {
                    enableDelivery();
                }
            })
            .create();
        deliveryDialog.setOnDismissListener(ignored -> deliveryDialog = null);
        deliveryDialog.show();
    }

    private void toggleCallListening() {
        if (appData == null) {
            status.setText(R.string.settings_load_failed);
            return;
        }
        if (!callsWithoutMessages() && Build.VERSION.SDK_INT >= 33
                && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS}, CALL_LISTENING_NOTIFICATION_REQUEST);
            return;
        }
        setCallsWithoutMessages(!callsWithoutMessages());
    }

    private void setCallsWithoutMessages(boolean enabled) {
        if (appData == null) {
            status.setText(R.string.settings_load_failed);
            return;
        }
        if (enabled && !CallListeningService.notificationsAvailable(this)) {
            callListeningStatus.setText(R.string.call_listening_notifications_required);
            return;
        }
        try {
            JSONObject updated = new JSONObject(appData.toString());
            updated.put(CallListeningService.CALLS_WITHOUT_MESSAGES, enabled);
            if (saveData(updated)) {
                updateDeliveryControls();
                if (!deliveryEnabled()) {
                    if (enabled && resumed) startDelivery();
                    else if (!enabled) stopService(new Intent(this, CallListeningService.class));
                }
            }
        } catch (JSONException error) {
            Log.e("TabulaRemus", "Could not save background call preference", error);
            status.setText(R.string.settings_save_failed);
        }
    }

    private void enableDelivery() {
        if (!CallListeningService.notificationsAvailable(this) || !MessageNotifications.notificationsAvailable(this)) {
            deliveryStatus.setText(R.string.delivery_notifications_required);
            return;
        }
        if (appData == null) {
            status.setText(R.string.settings_load_failed);
            return;
        }
        try {
            JSONObject updated = new JSONObject(appData.toString());
            updated.put(CallListeningService.DELIVERY_ENABLED, true);
            if (saveData(updated)) {
                updateDeliveryControls();
                if (resumed) startDelivery();
            }
        } catch (JSONException error) {
            Log.e("TabulaRemus", "Could not enable background delivery", error);
            status.setText(R.string.settings_save_failed);
        }
    }

    private void startDelivery() {
        boolean messages = deliveryEnabled();
        if (!CallListeningService.notificationsAvailable(this)
                || (messages && !MessageNotifications.notificationsAvailable(this))) {
            if (messages) deliveryStatus.setText(R.string.delivery_notifications_required);
            else callListeningStatus.setText(R.string.call_listening_notifications_required);
            return;
        }

        try {
            Intent service = new Intent(this, CallListeningService.class);
            if (messages) service.setAction(CallListeningService.ACTION_SYNC_MESSAGES);
            if (startForegroundService(service) == null) throw new IllegalStateException("Service unavailable");
            if (messages) deliveryStatus.setText(R.string.delivery_requested);
            else callListeningStatus.setText(R.string.call_listening_requested);
        } catch (IllegalStateException | SecurityException error) {
            Log.e("TabulaRemus", "Could not start background delivery", error);
            if (messages) deliveryStatus.setText(R.string.delivery_start_failed);
            else callListeningStatus.setText(R.string.call_listening_start_failed);
        }
    }

    private void requestDefaultDeliveryNotifications() {
        if (Build.VERSION.SDK_INT < 33 || !deliveryEnabled()
                || checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
                || appData.optBoolean(DELIVERY_NOTIFICATION_ASKED, false)) return;
        try {
            JSONObject updated = new JSONObject(appData.toString());
            updated.put(DELIVERY_NOTIFICATION_ASKED, true);
            if (saveData(updated)) {
                requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS}, DEFAULT_DELIVERY_NOTIFICATION_REQUEST);
            }
        } catch (JSONException error) {
            Log.e("TabulaRemus", "Could not save notification permission state", error);
            status.setText(R.string.settings_save_failed);
        }
    }

    private void updateSendEnabled() {
        if (send == null) return;
        send.setEnabled(!sending && connection != null && contactAlias(peerKey) != null
            && (deliveryEnabled() || connection.isConnected())
            && (!connection.isConnected() || !connection.deliveryNegotiating()));
    }

    private void saveSetup(SetupQr setup) {
        if (appData == null) {
            status.setText(R.string.settings_load_failed);
            return;
        }
        try {
            JSONObject updated = new JSONObject(appData.toString());
            updated.put("setup", setup.encode());
            if (saveData(updated)) {
                applySetup(setup);
                status.setText(R.string.settings_saved);
                showPanel(contactsPanel);
            }
        } catch (JSONException error) {
            Log.e("TabulaRemus", "Could not update setup", error);
            status.setText(R.string.settings_save_failed);
        }
    }

    void importSetup(String payload) {
        try {
            saveSetup(SetupQr.decode(payload));
        } catch (IllegalArgumentException error) {
            status.setText(R.string.invalid_setup);
        }
    }

    private void saveManualSettings() {
        try {
            saveSetup(new SetupQr(relayHost.getText().toString().trim(),
                parseRelayPort(relayPort.getText().toString()), relayRoom.getText().toString().trim().toLowerCase(Locale.ROOT),
                turnAddress.getText().toString().trim(), parseRelayPort(turnPort.getText().toString()),
                turnUser.getText().toString().trim(), turnPassword.getText().toString()));
        } catch (IOException | IllegalArgumentException error) {
            status.setText(R.string.invalid_setup);
        }
    }

    private void refreshContacts() throws JSONException {
        contactsRevision++;
        contactsList.removeAllViews();
        JSONArray contacts = appData.has("contacts") ? appData.getJSONArray("contacts") : new JSONArray();
        for (int i = 0; i < contacts.length(); i++) {
            JSONObject contact = contacts.getJSONObject(i);
            String alias = contact.getString("alias");
            String key = contact.getString("key");
            int index = i;
            LinearLayout row = contactRow(alias);
            Button entry = rowName(alias);
            entry.setOnClickListener(v -> selectContact(alias, key));
            entry.setOnLongClickListener(v -> {
                new AlertDialog.Builder(this).setTitle(alias)
                    .setItems(new String[]{getString(R.string.edit_contact), getString(R.string.delete_contact)},
                        (dialog, choice) -> {
                            if (choice == 0) editContact(index, alias, key);
                            else deleteContact(index);
                        }).show();
                return true;
            });
            row.addView(entry, new LinearLayout.LayoutParams(0, dp(56), 1));
            Button call = rowAction(getString(R.string.call_start));
            call.setContentDescription(getString(R.string.call_contact, alias));
            call.setOnClickListener(v -> selectContact(alias, key, true));
            row.addView(call, new LinearLayout.LayoutParams(dp(54), dp(48)));
            Button message = rowAction(getString(R.string.message_action));
            message.setContentDescription(getString(R.string.message_contact, alias));
            message.setOnClickListener(v -> selectContact(alias, key));
            row.addView(message, new LinearLayout.LayoutParams(dp(72), dp(48)));
            contactsList.addView(row);
            contactsList.addView(divider());
        }
        if (contacts.length() == 0) contactsList.addView(label(getString(R.string.no_contacts), 14));
        else contactsList.addView(label(getString(R.string.contact_instructions), 13));
    }

    private LinearLayout contactRow(String alias) {
        LinearLayout row = new LinearLayout(this);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(0, dp(7), 0, dp(7));
        TextView avatar = label(initials(alias), 18);
        avatar.setGravity(Gravity.CENTER);
        avatar.setPadding(0, 0, 0, 0);
        avatar.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        avatar.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        GradientDrawable background = new GradientDrawable();
        background.setColor(PANEL);
        background.setStroke(dp(1), Color.LTGRAY);
        avatar.setBackground(background);
        LinearLayout.LayoutParams avatarSize = new LinearLayout.LayoutParams(dp(48), dp(48));
        avatarSize.setMarginEnd(dp(10));
        row.addView(avatar, avatarSize);
        return row;
    }

    private String initials(String alias) {
        String[] parts = alias.trim().split("\\s+");
        StringBuilder text = new StringBuilder();
        text.appendCodePoint(parts[0].codePointAt(0));
        if (parts.length > 1) text.appendCodePoint(parts[parts.length - 1].codePointAt(0));
        return text.toString().toUpperCase(Locale.getDefault());
    }

    private Button rowName(String alias) {
        Button name = button(alias);
        name.setBackgroundColor(Color.TRANSPARENT);
        name.setGravity(Gravity.CENTER_VERTICAL | Gravity.START);
        name.setPadding(0, 0, dp(4), 0);
        name.setMinWidth(0);
        name.setTextSize(16);
        name.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        name.setSingleLine(true);
        name.setEllipsize(TextUtils.TruncateAt.END);
        return name;
    }

    private Button rowAction(String text) {
        Button action = button(text);
        action.setBackgroundColor(Color.TRANSPARENT);
        action.setPadding(0, 0, 0, 0);
        action.setMinWidth(0);
        action.setTextSize(12);
        return action;
    }

    private View divider() {
        View divider = new View(this);
        divider.setBackgroundColor(HOVER);
        divider.setLayoutParams(new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, dp(1)));
        return divider;
    }

    private void refreshChats() {
        LinkedHashMap<String, String> aliases = new LinkedHashMap<>();
        try {
            JSONArray contacts = appData.has("contacts") ? appData.getJSONArray("contacts") : new JSONArray();
            for (int i = 0; i < contacts.length(); i++) {
                JSONObject contact = contacts.getJSONObject(i);
                aliases.put(contact.getString("key"), contact.getString("alias"));
            }
        } catch (JSONException error) {
            Log.e("TabulaRemus", "Could not load contacts for chats", error);
            chatsList.removeAllViews();
            chatsList.addView(label(getString(R.string.settings_load_failed), 14));
            return;
        }
        chatsList.removeAllViews();
        chatsList.addView(label(getString(R.string.chats_loading), 14));
        long revision = contactsRevision;
        Context context = getApplicationContext();
        historyWorker.execute(() -> {
            LinkedHashMap<String, ConversationStore.Entry> previews = new LinkedHashMap<>();
            try (ConversationStore store = new ConversationStore(context)) {
                for (String key : aliases.keySet()) {
                    ConversationStore.Entry entry = store.latest(key);
                    if (entry != null) previews.put(key, entry);
                }
                List<Map.Entry<String, ConversationStore.Entry>> ordered = new ArrayList<>(previews.entrySet());
                ordered.sort((first, second) -> Long.compare(second.getValue().id, first.getValue().id));
                runOnUiThread(() -> {
                    if (revision != contactsRevision || isFinishing() || isDestroyed()) return;
                    chatsList.removeAllViews();
                    if (ordered.isEmpty()) chatsList.addView(label(getString(R.string.no_chats), 14));
                    for (Map.Entry<String, ConversationStore.Entry> chat : ordered) {
                        String key = chat.getKey();
                        String alias = aliases.get(key);
                        ConversationStore.Entry last = chat.getValue();
                        LinearLayout row = contactRow(alias);
                        LinearLayout details = panel();
                        Button name = rowName(alias);
                        name.setOnClickListener(v -> selectContact(alias, key));
                        details.addView(name, new LinearLayout.LayoutParams(
                            LinearLayout.LayoutParams.MATCH_PARENT, dp(48)));
                        TextView preview = label(last.own ? getString(R.string.own_message, last.text) : last.text, 13);
                        preview.setTextColor(Color.LTGRAY);
                        preview.setPadding(0, 0, 0, 0);
                        preview.setSingleLine(true);
                        preview.setEllipsize(TextUtils.TruncateAt.END);
                        details.addView(preview);
                        row.addView(details, new LinearLayout.LayoutParams(0,
                            LinearLayout.LayoutParams.WRAP_CONTENT, 1));
                        row.setOnClickListener(v -> selectContact(alias, key));
                        chatsList.addView(row);
                        chatsList.addView(divider());
                    }
                });
            } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException | IllegalStateException error) {
                Log.e("TabulaRemus", "Could not load chat previews", error);
                runOnUiThread(() -> {
                    if (revision != contactsRevision || isFinishing() || isDestroyed()) return;
                    chatsList.removeAllViews();
                    chatsList.addView(label(getString(R.string.history_load_failed), 14));
                });
            }
        });
    }

    private void selectContact(String alias, String key) {
        selectContact(alias, key, false);
    }

    private void selectContact(String alias, String key, boolean call) {
        invalidateCallAlertRequest();
        if (appData == null) {
            status.setText(R.string.settings_load_failed);
            return;
        }
        if (ownKey.equalsIgnoreCase(key)) {
            status.setText(R.string.contact_own_key);
            return;
        }
        if (key.equalsIgnoreCase(peerKey) && connection != null
                && (connection.isConnected() || automaticConnecting)) {
            selectedContact.setText(getString(R.string.selected_contact, alias));
            showPanel(call ? callsPanel : messagesPanel);
            if (!call) loadHistory(key, generation, historyBefore, viewingOlderHistory);
            if (call && callId == null) {
                if (connection.isConnected()) {
                    requestCall();
                } else {
                    waitForContactCall();
                }
            }
            return;
        }
        peerKey = key;
        resetConnection();
        if (connection == null) return;
        selectedContact.setText(getString(R.string.selected_contact, alias));
        showPanel(call ? callsPanel : messagesPanel);
        loadHistory(key, generation, Long.MAX_VALUE, false);
        updateSendEnabled();
        if (call) {
            waitForContactCall();
        } else openAutomatic(key);
    }

    private void waitForContactCall() {
        if (callId != null || (activeCallService != null && activeCallService.hasCall())) return;
        pendingContactCall = true;
        callId = CallSignal.newId();
        outgoingCall = true;
        callStatus.setText(R.string.call_waiting_contact);
        requestMicrophone(true);
    }

    private void editContact(int index, String alias, String key) {
        editContact(index, alias, key, null, false);
    }

    private void editContact(int index, String alias, String key, SetupQr invitedSetup) {
        editContact(index, alias, key, invitedSetup, true);
    }

    private void editContact(int index, String alias, String key, SetupQr invitedSetup, boolean reply) {
        LinearLayout form = panel();
        EditText aliasField = field(getString(R.string.contact_alias), InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_WORDS);
        aliasField.setText(alias);
        form.addView(aliasField);
        AlertDialog dialog = new AlertDialog.Builder(this)
            .setTitle(index < 0 ? R.string.add_contact : R.string.edit_contact)
            .setView(form).setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(R.string.save, null).create();
        contactDialog = dialog;
        dialog.setOnDismissListener(ignored -> {
            if (contactDialog == dialog) contactDialog = null;
        });
        dialog.setOnShowListener(ignored -> dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
            String name = aliasField.getText().toString().trim();
            String publicKey = key.replaceAll("\\s", "").toLowerCase(Locale.ROOT);
            try {
                if (appData == null) throw new IOException(getString(R.string.settings_load_failed));
                if (name.isEmpty() || name.length() > 80) throw new IOException(getString(R.string.invalid_alias));
                parseKey(publicKey);
                if (publicKey.equals(ownKey)) throw new IOException(getString(R.string.contact_own_key));
                JSONObject updated = new JSONObject(appData.toString());
                JSONArray contacts = updated.has("contacts") ? updated.getJSONArray("contacts") : new JSONArray();
                for (int i = 0; i < contacts.length(); i++) {
                    if (i != index && publicKey.equals(contacts.getJSONObject(i).getString("key"))) {
                        throw new IOException(getString(R.string.contact_duplicate));
                    }
                }
                JSONObject contact = new JSONObject().put("alias", name).put("key", publicKey);
                if (index < 0) contacts.put(contact);
                else contacts.put(index, contact);
                updated.put("contacts", contacts);
                boolean setupChanged = invitedSetup != null
                    && !invitedSetup.encode().equals(updated.optString("setup"));
                if (invitedSetup != null) updated.put("setup", invitedSetup.encode());
                if (saveData(updated)) {
                    if (invitedSetup != null) applySetup(invitedSetup);
                    if (setupChanged) {
                        resetConnection();
                        selectedContact.setText(R.string.no_contact_selected);
                    }
                    refreshContacts();
                    dialog.dismiss();
                    status.setText(R.string.contact_saved);
                    if (reply) showKeyQr(true);
                }
            } catch (IOException | JSONException error) {
                aliasField.setError(error.getMessage());
            }
        }));
        dialog.show();
    }

    private void deleteContact(int index) {
        if (appData == null) return;
        try {
            JSONObject updated = new JSONObject(appData.toString());
            JSONArray contacts = updated.getJSONArray("contacts");
            contacts.remove(index);
            if (saveData(updated)) {
                refreshContacts();
                status.setText(R.string.contact_deleted);
            }
        } catch (JSONException error) {
            Log.e("TabulaRemus", "Could not remove contact", error);
            status.setText(R.string.settings_save_failed);
        }
    }

    private void resetConnection() {
        cancelAutomaticRetry();
        endCall(false, getString(R.string.call_idle));
        long current = ++generation;
        closeConnection();
        callWifi = null;
        callNetwork = null;
        callTurn = null;
        relayMode = false;
        automaticRelay = false;
        automaticConnecting = false;
        messages.clear();
        transcript.setText(R.string.no_messages);
        historyWarning.setText("");
        olderMessages.setEnabled(false);
        latestMessages.setEnabled(false);
        oldestMessage = 0;
        sending = false;
        historyBefore = Long.MAX_VALUE;
        viewingOlderHistory = false;
        send.setEnabled(false);
        scan.setEnabled(false);
        showQr.setEnabled(false);
        listen.setEnabled(false);
        connect.setEnabled(false);
        relayListen.setEnabled(false);
        relayConnect.setEnabled(false);
        ownKey = "";
        connectionToken = new Object();
        connectionEvents = connectionListener(current, peerKey, connectionToken);
        try {
            byte[] privateKey = new IdentityStore(this).loadOrCreate();
            try {
                connection = new RemusConnection(connectionEvents, privateKey);
            } finally {
                Arrays.fill(privateKey, (byte) 0);
            }
            ownKey = hex(connection.publicKey());
            scan.setEnabled(true);
            showQr.setEnabled(true);
            listen.setEnabled(true);
            connect.setEnabled(true);
            relayListen.setEnabled(true);
            relayConnect.setEnabled(true);
            status.setText(R.string.exchange_keys);
            updateAddress();
        } catch (IOException | GeneralSecurityException | IllegalStateException | ProviderException error) {
            Log.e("TabulaRemus", "Could not load identity", error);
            closeConnection();
            status.setText(R.string.identity_unavailable);
        }
        updateCallButtons();
    }

    private RemusConnection.Listener connectionListener(long current, String messagePeer, Object token) {
        return new RemusConnection.Listener() {
            private void update(Runnable action) {
                runOnUiThread(() -> {
                    if (generation == current && !isFinishing() && !isDestroyed()) action.run();
                });
            }
            @Override public void onConnected() {
                update(() -> {
                    automaticConnecting = false;
                    status.setText(R.string.connected);
                    updateSendEnabled();
                    updateCallButtons();
                });
            }
            @Override public void onDeliveryCapabilitiesChanged() {
                update(MainActivity.this::updateSendEnabled);
            }
            @Override public void onMessage(String text) {
                saveMessage(messagePeer, current, false, text, null);
            }
            @Override public void onCallSignal(CallSignal signal) {
                runOnUiThread(() -> {
                    if (activeCallService != null && activeCallService.hasCall()
                            && activeCallService.ownsToken(token)) {
                        activeCallService.acceptForwardedSignal(signal);
                    } else if (generation == current && !isFinishing() && !isDestroyed()) {
                        receiveCallSignal(signal);
                    }
                });
            }
            @Override public void onError(String error) {
                update(() -> status.setText(error));
            }
            @Override public void onClosed() {
                runOnUiThread(() -> {
                    if (activeCallService != null && activeCallService.hasCall()
                            && activeCallService.ownsToken(token)) {
                        activeCallService.acceptForwardedClosed();
                        return;
                    }
                    if (generation != current || isFinishing() || isDestroyed()) return;
                    automaticConnecting = false;
                    updateSendEnabled();
                    listen.setEnabled(false);
                    connect.setEnabled(false);
                    relayListen.setEnabled(false);
                    relayConnect.setEnabled(false);
                    status.append(getString(R.string.disconnected));
                    String reason = activeCallService != null && activeCallService.ownsToken(token)
                        ? activeCallService.endedReason() : null;
                    endCall(false, reason == null ? getString(R.string.call_connection_lost) : reason);
                    if (automaticRelay) scheduleAutomaticRetry(current, messagePeer);
                });
            }
        };
    }

    private void closeConnection() {
        RemusConnection old = connection;
        connection = null;
        if (old != null) connectionCloser.execute(old::close);
    }

    private void updateAddress() {
        try {
            Wifi wifi = wifi();
            address.setText(getString(R.string.wifi_address, wifi.address.getHostAddress()));
        } catch (IOException error) {
            address.setText(error.getMessage());
        }
    }

    private void open(boolean initiator) {
        final byte[] key;
        final int selectedPort;
        final Wifi wifi;
        final Inet4Address remote;
        try {
            key = parseKey(peerKey);
            selectedPort = Integer.parseInt(port.getText().toString());
            if (selectedPort < 1024 || selectedPort > 65535) throw new IOException(getString(R.string.invalid_port_range));
            wifi = wifi();
            remote = initiator ? parseAddress(peerAddress.getText().toString()) : null;
            if (initiator && (!sameSubnet(wifi.address, remote, wifi.prefix)
                    || wifi.address.equals(remote))) {
                throw new IOException(getString(R.string.wrong_subnet));
            }
        } catch (NumberFormatException error) {
            status.setText(R.string.invalid_port);
            return;
        } catch (IOException error) {
            status.setText(error.getMessage());
            return;
        }
        address.setText(getString(R.string.wifi_address, wifi.address.getHostAddress()));
        callWifi = wifi;
        callNetwork = wifi.network;
        callTurn = null;
        relayMode = false;
        automaticRelay = false;
        listen.setEnabled(false);
        connect.setEnabled(false);
        relayListen.setEnabled(false);
        relayConnect.setEnabled(false);
        status.setText(initiator ? R.string.connecting : R.string.listening);
        RemusConnection active = connection;
        long current = generation;
        networkWorker.execute(() -> {
            try {
                Socket socket;
                if (initiator) {
                    socket = wifi.network.getSocketFactory().createSocket();
                    active.setSocket(socket);
                    socket.connect(new InetSocketAddress(remote, selectedPort), 10000);
                } else {
                    ServerSocket server = new ServerSocket();
                    active.setServer(server);
                    server.bind(new InetSocketAddress(wifi.address, selectedPort), 1);
                    server.setSoTimeout(120000);
                    socket = server.accept();
                    if (!(socket.getInetAddress() instanceof Inet4Address)
                            || !sameSubnet(wifi.address, (Inet4Address) socket.getInetAddress(), wifi.prefix)) {
                        socket.close();
                        throw new IOException(getString(R.string.wrong_incoming_subnet));
                    }
                }
                startSession(active, socket, key, initiator);
            } catch (IOException | SecurityException error) {
                active.close();
                runOnUiThread(() -> {
                    if (generation == current && !isFinishing() && !isDestroyed()) {
                        status.setText(getString(R.string.connection_failed, error.getMessage()));
                    }
                });
            }
        });
    }

    private void openAutomatic(String peer) {
        automaticRelay = true;
        final byte[] key;
        final Network network;
        final String turnIp;
        try {
            key = parseKey(peer);
            turnIp = parseAddress(getString(R.string.default_turn_address)).getHostAddress();
            ConnectivityManager manager = (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
            network = manager.getActiveNetwork();
            NetworkCapabilities capabilities = network == null ? null : manager.getNetworkCapabilities(network);
            if (capabilities == null || !capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                    || capabilities.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                    || (!capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
                        && !capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR))) {
                throw new IOException(getString(R.string.relay_network_unavailable));
            }
        } catch (IOException error) {
            status.setText(error.getMessage());
            if (pendingContactCall) {
                endCall(false, getString(R.string.call_could_not_connect));
                callStatus.setText(R.string.call_could_not_connect);
                updateCallButtons();
            }
            if (pendingIncomingCall != null) {
                ignorePendingIncomingCall();
                callStatus.setText(R.string.call_could_not_connect);
                updateCallButtons();
            }
            scheduleAutomaticRetry(generation, peer);
            return;
        }
        callWifi = null;
        callNetwork = network;
        relayMode = true;
        automaticRelay = true;
        automaticConnecting = true;
        listen.setEnabled(false);
        connect.setEnabled(false);
        relayListen.setEnabled(false);
        relayConnect.setEnabled(false);
        status.setText(R.string.relay_connecting);
        RemusConnection active = connection;
        long current = generation;
        boolean initiator = RelayTransport.initiatorFor(ownKey, peer);
        networkWorker.execute(() -> {
            try {
                AutoRelayTransport.Connected connected = automaticConnector.connect(network, active,
                    getString(R.string.default_relay_host), 41415, key, turnIp, 3479);
                runOnUiThread(() -> {
                    if (generation == current && !isFinishing() && !isDestroyed()) callTurn = connected.turn;
                });
                startSession(active, connected.socket, key, initiator);
            } catch (IOException | SecurityException | IllegalStateException error) {
                active.close();
                runOnUiThread(() -> {
                    if (generation == current && !isFinishing() && !isDestroyed()) {
                        automaticConnecting = false;
                        status.setText(getString(R.string.connection_failed, error.getMessage()));
                        if (pendingContactCall) {
                            endCall(false, getString(R.string.call_could_not_connect));
                            callStatus.setText(R.string.call_could_not_connect);
                            updateCallButtons();
                        }
                        scheduleAutomaticRetry(current, peer);
                    }
                });
            }
        });
    }

    private void scheduleAutomaticRetry(long current, String peer) {
        if (automaticRetryAt >= 0 && automaticRetryGeneration == current
                && peer.equalsIgnoreCase(automaticRetryPeer)) return;
        cancelAutomaticRetry();
        automaticRetryGeneration = current;
        automaticRetryPeer = peer;
        automaticRetryAt = SystemClock.elapsedRealtime() + MailboxSynchronizer.MESSAGE_RETRY_MS;
        armAutomaticRetry();
    }

    private void armAutomaticRetry() {
        main.removeCallbacks(automaticRetry);
        if (resumed && automaticRetryAt >= 0) {
            main.postDelayed(automaticRetry, Math.max(0, automaticRetryAt - SystemClock.elapsedRealtime()));
        }
    }

    private void cancelAutomaticRetry() {
        main.removeCallbacks(automaticRetry);
        automaticRetryAt = -1;
        automaticRetryPeer = null;
    }

    private void retryAutomaticConnection() {
        long current = automaticRetryGeneration;
        String peer = automaticRetryPeer;
        if (!resumed || isFinishing() || isDestroyed()) return;
        if (automaticRetryAt < 0 || generation != current || !automaticRelay
                || peer == null || !peer.equalsIgnoreCase(peerKey) || contactAlias(peer) == null) {
            cancelAutomaticRetry();
            return;
        }
        if (automaticConnecting || (connection != null && connection.isConnected())
                || callId != null || pendingContactCall || pendingIncomingCall != null
                || (activeCallService != null && activeCallService.hasCall())) {
            automaticRetryAt = SystemClock.elapsedRealtime() + MailboxSynchronizer.MESSAGE_RETRY_MS;
            armAutomaticRetry();
            return;
        }
        long before = historyBefore;
        boolean older = viewingOlderHistory;
        resetConnection();
        if (connection != null) {
            loadHistory(peer, generation, before, older);
            openAutomatic(peer);
        }
    }

    private void openRelay(boolean initiator) {
        openRelay(initiator, false);
    }

    private void openRelay(boolean initiator, boolean contactRouting) {
        final byte[] key;
        final byte[] room;
        final byte[] localKey;
        final String host;
        final int selectedPort;
        final TurnSettings turn;
        final Network network;
        try {
            key = parseKey(peerKey);
            localKey = contactRouting ? parseKey(ownKey) : null;
            try {
                room = parseKey(relayRoom.getText().toString());
            } catch (IOException error) {
                throw new IOException(getString(R.string.relay_invalid_room), error);
            }
            host = relayHost.getText().toString().trim();
            if (!host.matches("[A-Za-z0-9.-]{1,253}")) throw new IOException(getString(R.string.relay_invalid_host));
            selectedPort = parseRelayPort(relayPort.getText().toString());
            String turnIp = parseAddress(turnAddress.getText().toString()).getHostAddress();
            int turnPortNumber = parseRelayPort(turnPort.getText().toString());
            String user = turnUser.getText().toString().trim();
            String password = turnPassword.getText().toString();
            if (user.isEmpty() || user.length() > 256 || password.isEmpty() || password.length() > 256) {
                throw new IOException(getString(R.string.turn_invalid_credentials));
            }
            turn = new TurnSettings(turnIp, turnPortNumber, user, password);
            ConnectivityManager manager = (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
            network = manager.getActiveNetwork();
            NetworkCapabilities capabilities = network == null ? null : manager.getNetworkCapabilities(network);
            if (capabilities == null || !capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                    || capabilities.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                    || (!capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
                        && !capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR))) {
                throw new IOException(getString(R.string.relay_network_unavailable));
            }
        } catch (IOException error) {
            status.setText(error.getMessage());
            return;
        }
        callWifi = null;
        callNetwork = network;
        callTurn = turn;
        relayMode = true;
        automaticRelay = false;
        listen.setEnabled(false);
        connect.setEnabled(false);
        relayListen.setEnabled(false);
        relayConnect.setEnabled(false);
        status.setText(R.string.relay_connecting);
        RemusConnection active = connection;
        long current = generation;
        networkWorker.execute(() -> {
            try {
                Socket socket = contactRouting
                    ? RelayTransport.connectContact(network, active, host, selectedPort, room,
                        localKey, key, initiator)
                    : RelayTransport.connect(network, active, host, selectedPort, room, initiator);
                startSession(active, socket, key, initiator);
            } catch (IOException | SecurityException error) {
                active.close();
                runOnUiThread(() -> {
                    if (generation == current && !isFinishing() && !isDestroyed()) {
                        status.setText(getString(R.string.connection_failed, error.getMessage()));
                    }
                });
            } finally {
                Arrays.fill(room, (byte) 0);
            }
        });
    }

    private void startSession(RemusConnection active, Socket socket, byte[] key, boolean initiator) {
        active.enableLiveDelivery(getApplicationContext(), key);
        new Thread(() -> active.run(socket, key, initiator), "remus-session").start();
    }

    private int parseRelayPort(String text) throws IOException {
        try {
            int value = Integer.parseInt(text);
            if (value >= 1 && value <= 65535) return value;
        } catch (NumberFormatException ignored) {
            // Report the same validation error for malformed and out-of-range ports.
        }
        throw new IOException(getString(R.string.relay_invalid_port));
    }

    private void sendMessage() {
        String text = message.getText().toString();
        RemusConnection active = connection;
        long current = generation;
        String target = peerKey;
        if (sending) return;
        if (active == null || contactAlias(target) == null) {
            status.setText(R.string.key_length);
            return;
        }
        if (active.isConnected() && active.deliveryNegotiating()) return;
        if (!active.isConnected() || (deliveryEnabled() && active.supportsLiveDelivery())) {
            if (deliveryEnabled()) queueMessage(target, text, current);
            else updateSendEnabled();
            return;
        }
        sending = true;
        send.setEnabled(false);
        sender.execute(() -> {
            try {
                active.send(text);
                saveMessage(target, current, true, text, () -> {
                        if (message.getText().toString().equals(text)) message.setText("");
                        sending = false;
                        updateSendEnabled();
                });
            } catch (IOException | IllegalStateException error) {
                runOnUiThread(() -> {
                    if (generation == current && !isFinishing() && !isDestroyed()) {
                        status.setText(getString(R.string.send_failed, error.getMessage()));
                        sending = false;
                        updateSendEnabled();
                    }
                });
            }
        });
    }

    private void queueMessage(String peer, String text, long current) {
        sending = true;
        updateSendEnabled();
        Context context = getApplicationContext();
        RemusConnection live = connection;
        historyWorker.execute(() -> {
            try {
                if (!new java.io.File(context.getFilesDir(), "identity.v1").exists()) {
                    throw new IOException("Device identity is unavailable");
                }
                byte[] privateKey = new IdentityStore(context).loadOrCreate();
                RemusConnection identity;
                try {
                    identity = new RemusConnection(new CallListeningService.IdentityListener(), privateKey);
                } finally {
                    Arrays.fill(privateKey, (byte) 0);
                }
                try (identity; ConversationStore store = new ConversationStore(context)) {
                    MailboxSynchronizer.queueMessage(identity, store, peer, text, System.currentTimeMillis());
                }
                if (live != null) live.requestLiveDelivery();
                runOnUiThread(() -> {
                    if (generation != current || isFinishing() || isDestroyed()) return;
                    if (message.getText().toString().equals(text)) message.setText("");
                    sending = false;
                    updateSendEnabled();
                    loadHistory(peer, current, Long.MAX_VALUE, false);
                    status.setText(R.string.delivery_queued);
                });
            } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException
                    | IllegalStateException error) {
                Log.e("TabulaRemus", "Could not queue outgoing message", error);
                runOnUiThread(() -> {
                    if (generation != current || isFinishing() || isDestroyed()) return;
                    sending = false;
                    updateSendEnabled();
                    status.setText(getString(R.string.send_failed, error.getMessage()));
                });
            }
        });
    }

    private void updateCallButtons() {
        boolean connected = connection != null && connection.isConnected();
        boolean pending = incomingOffer != null && voiceCall == null && !waitingForMicrophone && !preparingCall;
        callButton.setEnabled((connected || contactAlias(peerKey) != null)
            && callId == null && !pendingContactCall && pendingIncomingCall == null
            && (activeCallService == null || !activeCallService.hasCall()));
        acceptCall.setEnabled(connected && pending);
        declineCall.setEnabled(connected && pending);
        hangupCall.setText(pendingContactCall ? R.string.call_cancel : R.string.call_hangup);
        hangupCall.setEnabled(pendingContactCall || (callId != null && !pending));
        boolean active = voiceCall != null || (activeCallService != null && activeCallService.hasCall()
            && !activeCallService.waitingForContact()
            && activeCallService.connection() == connection);
        muteCall.setEnabled(active);
        speakerCall.setEnabled(active);
    }

    private void requestCall() {
        requestCall(null);
    }

    private void requestCall(String invitedId) {
        if (connection == null || !connection.isConnected() || callId != null) return;
        callId = invitedId == null ? CallSignal.newId() : invitedId;
        outgoingCall = true;
        startCallTimeout(callId);
        requestMicrophone(true);
    }

    private void requestMicrophone(boolean outgoing) {
        if (callId == null || outgoing != outgoingCall) return;
        if (!getPackageManager().hasSystemFeature(PackageManager.FEATURE_MICROPHONE)) {
            endCall(!outgoing, getString(R.string.microphone_unavailable));
            return;
        }
        List<String> permissions = new ArrayList<>();
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            permissions.add(Manifest.permission.RECORD_AUDIO);
        }
        if (Build.VERSION.SDK_INT >= 33
                && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            permissions.add(Manifest.permission.POST_NOTIFICATIONS);
        }
        if (!permissions.isEmpty()) {
            waitingForMicrophone = true;
            callStatus.setText(R.string.call_permission_request);
            updateCallButtons();
            requestPermissions(permissions.toArray(new String[0]), MICROPHONE_REQUEST);
        } else if (!ActiveCallService.notificationsAvailable(this)) {
            endCall(!outgoing, getString(R.string.active_call_notifications_required));
        } else {
            beginCall();
        }
    }

    private void beginCall() {
        if (preparingCall) return;
        waitingForMicrophone = false;
        microphoneGrantedPending = false;
        final String id = callId;
        if (pendingContactCall && id != null) {
            startVoiceCall(id);
            return;
        }
        if (id == null || connection == null || !connection.isConnected()) {
            endCall(false, getString(R.string.call_connection_lost));
            return;
        }
        startVoiceCall(id);
    }

    private void startVoiceCall(String id) {
        try {
            if (pendingContactCall) {
                preparingCall = true;
                startingOutgoingCall = true;
                pendingContactCall = false;
                Intent service = new Intent(this, ActiveCallService.class)
                    .setAction(ActiveCallService.ACTION_OUTGOING)
                    .putExtra(ActiveCallService.EXTRA_PEER, peerKey)
                    .putExtra(ActiveCallService.EXTRA_OUTGOING_ID, id);
                if (activeCallService != null) activeCallService.prepareStart();
                if (startForegroundService(service) == null) throw new IOException("Call service is unavailable");
                if (!activeCallBound) {
                    activeCallBound = bindService(service, activeCallBinding, Context.BIND_AUTO_CREATE);
                    if (!activeCallBound) throw new IOException("Could not bind call service");
                }
                if (activeCallService != null) {
                    ActiveCallService active = activeCallService;
                    active.whenReady(() -> {
                        if (active != activeCallService || isDestroyed()) return;
                        if (active.hasCall()) restoreActiveCall();
                        else endCall(false, active.endedReason() == null
                            ? getString(R.string.call_could_not_connect) : active.endedReason());
                    });
                }
                updateCallButtons();
                return;
            }
            if (!relayMode && (callWifi == null || !callWifi.address.getHostAddress().equals(connection.localAddress()))) {
                throw new IOException("The connected Wi-Fi address has changed.");
            }
            preparingCall = true;
            pendingServiceCall = id;
            callStatus.setText(outgoingCall ? R.string.call_connecting : R.string.call_answering);
            Intent service = new Intent(this, ActiveCallService.class);
            if (activeCallService != null) activeCallService.prepareStart();
            startForegroundService(service);
            if (!activeCallBound) {
                activeCallBound = bindService(service, activeCallBinding, Context.BIND_AUTO_CREATE);
                if (!activeCallBound) throw new IOException("Could not bind active call service");
            }
            if (activeCallService != null) {
                startServiceWhenReady();
            }
            updateCallButtons();
        } catch (IOException | IllegalStateException | SecurityException error) {
            startingOutgoingCall = false;
            pendingServiceCall = null;
            endCall(true, getString(R.string.call_failed, error.getMessage()));
        }
    }

    private void startServiceWhenReady() {
        ActiveCallService service = activeCallService;
        if (service == null) return;
        service.whenReady(() -> {
            if (service != activeCallService || pendingServiceCall == null) return;
            String requested = pendingServiceCall;
            pendingServiceCall = null;
            startServiceCall(requested);
        });
    }

    private void startServiceCall(String requested) {
        if (!requested.equals(callId) || activeCallService == null || isDestroyed()) return;
        try {
            activeCallService.startCall(connection, connectionEvents, connectionToken, peerKey, requested, outgoingCall,
                incomingOffer == null ? null : incomingOffer.payload, callNetwork, callTurn, relayMode, automaticRelay);
            preparingCall = false;
            incomingOffer = null;
            muted = false;
            speaker = false;
            showActiveCallState();
        } catch (IOException | IllegalStateException | SecurityException error) {
            Log.e("TabulaRemus", "Could not start service-owned call", error);
            activeCallService.stopIfIdle();
            endCall(true, getString(R.string.call_failed, error.getMessage()));
        }
    }

    private void showActiveCallState() {
        ActiveCallService service = activeCallService;
        if (service == null || !service.hasCall() || service.connection() != connection) return;
        callConnected = service.isConnected();
        muted = service.isMuted();
        speaker = service.isSpeaker();
        muteCall.setText(muted ? R.string.call_unmute : R.string.call_mute);
        speakerCall.setText(speaker ? R.string.call_earpiece : R.string.call_speaker);
        callStatus.setText(service.waitingForContact()
            ? (service.alertUnavailable() ? R.string.call_alert_send_unavailable : R.string.call_waiting_contact)
            : callConnected ? R.string.call_connected : R.string.call_connecting);
        updateCallButtons();
    }

    private void restoreActiveCall() {
        ActiveCallService service = activeCallService;
        if (service == null || !service.hasCall()) return;
        startingOutgoingCall = false;
        pendingContactCall = false;
        preparingCall = false;
        waitingForMicrophone = false;
        if (connection != service.connection()) {
            ++generation;
            closeConnection();
            connection = service.connection();
            peerKey = service.peer();
            connectionToken = new Object();
            connectionEvents = connectionListener(generation, peerKey, connectionToken);
            ownKey = hex(connection.publicKey());
            callNetwork = service.network();
            callTurn = service.turn();
            relayMode = service.relay();
            automaticRelay = service.automaticRelay();
            if (!relayMode) {
                try {
                    callWifi = wifi();
                } catch (IOException error) {
                    Log.w("TabulaRemus", "Call Wi-Fi is unavailable", error);
                    callWifi = null;
                }
            }
            String alias = getString(R.string.active_call_contact);
            JSONArray contacts = appData == null ? null : appData.optJSONArray("contacts");
            if (contacts != null) {
                for (int i = 0; i < contacts.length(); i++) {
                    JSONObject contact = contacts.optJSONObject(i);
                    if (contact != null && peerKey.equalsIgnoreCase(contact.optString("key"))) {
                        alias = contact.optString("alias", getString(R.string.active_call_contact));
                        break;
                    }
                }
            }
            selectedContact.setText(getString(R.string.selected_contact, alias));
            status.setText(R.string.connected);
            updateSendEnabled();
            loadHistory(peerKey, generation, Long.MAX_VALUE, false);
        }
        callId = service.callId();
        showPanel(callsPanel);
        showActiveCallState();
    }

    private void receiveCallSignal(CallSignal signal) {
        if (!resumed && contactAlias(peerKey) != null && (deliveryEnabled() || callsWithoutMessages())) {
            CallListeningService.receiveLiveCallAlert(getApplicationContext(), peerKey, signal);
            if (signal.type.equals("offer") && callId == null) return;
        }
        if (signal.type.equals("offer")) {
            if (signal.id.equals(callId) && incomingOffer != null) return;
            if (!resumed || callId != null || signal.id.equals(ignoredIncomingCall)) {
                sendCallSignal(signal.id, "decline", "");
                return;
            }
            boolean liveBeforeInvitation = pendingIncomingCall == null && (deliveryEnabled() || callsWithoutMessages())
                && contactAlias(peerKey) != null;
            if (liveBeforeInvitation) {
                pendingIncomingCall = signal.id;
                pendingIncomingExpires = System.currentTimeMillis() + CALL_TIMEOUT_MS;
            }
            if (pendingIncomingCall != null) {
                if (signal.id.equals(pendingIncomingCall) && validatingIncomingOffer) return;
                if (!signal.id.equals(pendingIncomingCall)
                        || System.currentTimeMillis() >= pendingIncomingExpires) {
                    sendCallSignal(signal.id, "decline", "");
                    return;
                }
                validatingIncomingOffer = true;
                String peer = peerKey;
                long current = generation;
                byte[] id;
                try {
                    id = CallSignal.idBytes(signal.id);
                } catch (IOException error) {
                    validatingIncomingOffer = false;
                    sendCallSignal(signal.id, "decline", "");
                    return;
                }
                historyWorker.execute(() -> validateIncomingOffer(peer, id, current, signal, liveBeforeInvitation));
                return;
            }
            showIncomingOffer(signal, CALL_TIMEOUT_MS);
        } else if (signal.id.equals(pendingIncomingCall)
                && (signal.type.equals("decline") || signal.type.equals("hangup"))) {
            ignorePendingIncomingCall();
            callStatus.setText(R.string.call_peer_ended);
            updateCallButtons();
        } else if (signal.id.equals(callId)) {
            if (signal.type.equals("answer") && outgoingCall && voiceCall != null && !callConnected) {
                try {
                    voiceCall.receiveAnswer(signal.payload);
                    callStatus.setText(R.string.call_answering);
                } catch (IOException | IllegalStateException error) {
                    endCall(true, getString(R.string.call_failed, error.getMessage()));
                }
            } else if (signal.type.equals("decline")) {
                endCall(false, getString(R.string.call_peer_declined));
            } else if (signal.type.equals("hangup")) {
                endCall(false, getString(R.string.call_peer_ended));
            }
        }
    }

    private void validateIncomingOffer(String peer, byte[] id, long current, CallSignal signal,
            boolean liveBeforeInvitation) {
        try (ConversationStore store = new ConversationStore(this)) {
            ConversationStore.CallAlert alert;
            synchronized (ConversationStore.CALL_ALERT_LOCK) {
                long now = System.currentTimeMillis();
                alert = liveBeforeInvitation
                    ? store.claimLiveCall(peer, id, now, now + CALL_TIMEOUT_MS)
                    : store.claimCall(peer, id, now);
                if (alert != null) new CallNotifications(this).cancel(peer, id);
            }
            runOnUiThread(() -> {
                if (generation != current || !signal.id.equals(pendingIncomingCall) || isDestroyed()) return;
                ignorePendingIncomingCall();
                if (alert == null || !resumed || System.currentTimeMillis() >= alert.expires) {
                    sendCallSignal(signal.id, "decline", "");
                    callStatus.setText(R.string.call_alert_unavailable);
                    updateCallButtons();
                    return;
                }
                showIncomingOffer(signal, Math.max(0, alert.expires - System.currentTimeMillis()));
            });
        } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException error) {
            Log.e("TabulaRemus", "Could not verify incoming call", error);
            runOnUiThread(() -> {
                if (generation != current || !signal.id.equals(pendingIncomingCall) || isDestroyed()) return;
                ignorePendingIncomingCall();
                sendCallSignal(signal.id, "decline", "");
                callStatus.setText(R.string.call_alert_unavailable);
                updateCallButtons();
            });
        }
    }

    private void ignorePendingIncomingCall() {
        ignoredIncomingCall = pendingIncomingCall;
        pendingIncomingCall = null;
        validatingIncomingOffer = false;
    }

    private void showIncomingOffer(CallSignal signal, long timeout) {
        try {
            if (relayMode) CallSdp.restrictRelay(signal.payload, callTurn.address, false);
            else CallSdp.restrict(signal.payload, connection.remoteAddress(), false);
        } catch (IOException error) {
            sendCallSignal(signal.id, "decline", "");
            callStatus.setText(getString(R.string.call_failed, error.getMessage()));
            return;
        }
        callId = signal.id;
        incomingOffer = signal;
        outgoingCall = false;
        callStatus.setText(R.string.call_incoming);
        startCallTimeout(callId, timeout);
        updateCallButtons();
        AlertDialog dialog = new AlertDialog.Builder(this)
            .setTitle(R.string.call_incoming_title)
            .setMessage(R.string.call_incoming)
            .setPositiveButton(R.string.call_accept, (ignored, which) -> requestMicrophone(false))
            .setNegativeButton(R.string.call_decline, (ignored, which) ->
                endCall(true, getString(R.string.call_declined)))
            .setOnCancelListener(ignored -> endCall(true, getString(R.string.call_declined)))
            .create();
        dialog.getWindow().setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE);
        incomingCallDialog = dialog;
        dialog.setOnDismissListener(ignored -> {
            if (incomingCallDialog == dialog) incomingCallDialog = null;
        });
        dialog.show();
    }

    private void startCallTimeout(String id) {
        startCallTimeout(id, CALL_TIMEOUT_MS);
    }

    private void startCallTimeout(String id, long timeout) {
        main.postDelayed(() -> {
            if (id.equals(callId) && !callConnected) endCall(true, getString(R.string.call_timeout));
        }, timeout);
    }

    private void sendCallSignal(String id, String type, String payload) {
        final CallSignal signal;
        try {
            signal = new CallSignal(id, type, payload);
        } catch (IOException error) {
            if (id.equals(callId)) endCall(false, getString(R.string.call_failed, error.getMessage()));
            return;
        }
        RemusConnection active = connection;
        long current = generation;
        if (active == null) return;
        sender.execute(() -> {
            try {
                active.sendCallSignal(signal);
            } catch (IOException | IllegalStateException error) {
                runOnUiThread(() -> {
                    if (generation == current && !isFinishing() && !isDestroyed()) {
                        if (id.equals(callId)) endCall(false, getString(R.string.call_failed, error.getMessage()));
                        else callStatus.setText(getString(R.string.call_failed, error.getMessage()));
                    }
                });
            }
        });
    }

    private void endCall(boolean notifyPeer, String reason) {
        startingOutgoingCall = false;
        pendingServiceCall = null;
        if (activeCallService != null && activeCallService.hasCall()
                && activeCallService.connection() == connection) {
            activeCallService.endCall(notifyPeer, reason);
            if (callId == null) return;
        }
        String oldId = callId;
        boolean decline = incomingOffer != null && voiceCall == null;
        pendingContactCall = false;
        if (pendingIncomingCall != null) ignorePendingIncomingCall();
        callId = null;
        incomingOffer = null;
        waitingForMicrophone = false;
        preparingCall = false;
        microphoneGrantedPending = false;
        callConnected = false;
        if (incomingCallDialog != null) {
            incomingCallDialog.dismiss();
            incomingCallDialog = null;
        }
        if (voiceCall != null) {
            VoiceCall oldCall = voiceCall;
            voiceCall = null;
            try {
                oldCall.close();
            } catch (IOException error) {
                reason = getString(R.string.call_failed, error.getMessage());
            }
        }
        if (notifyPeer && oldId != null && connection != null && connection.isConnected()) {
            sendCallSignal(oldId, decline ? "decline" : "hangup", "");
        }
        callStatus.setText(reason);
        updateCallButtons();
    }

    private void showKeyQr() {
        showKeyQr(false);
    }

    private void showKeyQr(boolean reply) {
        try {
            String localAddress;
            try {
                localAddress = reply ? null : wifi().address.getHostAddress();
            } catch (IOException error) {
                localAddress = null;
            }
            BitMatrix matrix = KeyQr.encode(ownKey, localAddress, 512);
            showQrImage(matrix, getString(reply ? R.string.finish_adding_title : R.string.qr_title),
                getString(reply ? R.string.finish_adding_message
                    : localAddress == null ? R.string.qr_key_only_warning : R.string.qr_share_warning),
                getString(R.string.qr_description));
        } catch (WriterException | IllegalArgumentException error) {
            status.setText(R.string.qr_generation_failed);
        }
    }

    private void showInviteQr() {
        try {
            BitMatrix matrix = KeyQr.encodeInvitation(ownKey, 512);
            showQrImage(matrix, getString(R.string.invite_contact),
                getString(R.string.invite_display_message), getString(R.string.invite_description));
        } catch (IllegalArgumentException | WriterException error) {
            Log.e("TabulaRemus", "Could not create invitation", error);
            status.setText(R.string.qr_generation_failed);
        }
    }

    private void showQrImage(BitMatrix matrix, String title, String message, String description) {
        int width = matrix.getWidth();
        int height = matrix.getHeight();
        int[] pixels = new int[width * height];
        for (int y = 0; y < height; y++) {
            for (int x = 0; x < width; x++) {
                pixels[y * width + x] = matrix.get(x, y) ? Color.BLACK : Color.WHITE;
            }
        }
        ImageView image = new ImageView(this);
        image.setImageBitmap(Bitmap.createBitmap(pixels, width, height, Bitmap.Config.ARGB_8888));
        image.setAdjustViewBounds(true);
        image.setContentDescription(description);
        AlertDialog dialog = new AlertDialog.Builder(this)
            .setTitle(title).setMessage(message).setView(image)
            .setPositiveButton(android.R.string.ok, null).create();
        dialog.getWindow().setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE);
        qrDialog = dialog;
        dialog.setOnDismissListener(ignored -> {
            if (qrDialog == dialog) qrDialog = null;
        });
        dialog.show();
    }

    private void requestScan() {
        if (!getPackageManager().hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)) {
            status.setText(R.string.camera_unavailable);
        } else if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{Manifest.permission.CAMERA}, CAMERA_REQUEST);
        } else {
            startScan();
        }
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == CAMERA_REQUEST) {
            if (grantResults.length > 0 && grantResults[0] == PackageManager.PERMISSION_GRANTED) {
                startScan();
            } else {
                status.setText(R.string.camera_permission_denied);
            }
        } else if (requestCode == MICROPHONE_REQUEST && waitingForMicrophone) {
            if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                endCall(!outgoingCall, getString(R.string.microphone_permission_denied));
            } else if (!ActiveCallService.notificationsAvailable(this)) {
                endCall(!outgoingCall, getString(R.string.active_call_notifications_required));
            } else {
                if (resumed) beginCall();
                else microphoneGrantedPending = true;
            }
        } else if (requestCode == DELIVERY_NOTIFICATION_REQUEST) {
            if (grantResults.length > 0 && grantResults[0] == PackageManager.PERMISSION_GRANTED) {
                enableDelivery();
            } else {
                deliveryStatus.setText(R.string.delivery_notifications_required);
            }
        } else if (requestCode == DEFAULT_DELIVERY_NOTIFICATION_REQUEST) {
            if (grantResults.length > 0 && grantResults[0] == PackageManager.PERMISSION_GRANTED) {
                if (deliveryEnabled() && resumed) startDelivery();
            } else if (deliveryEnabled()) {
                deliveryStatus.setText(R.string.delivery_notifications_required);
            }
        } else if (requestCode == CALL_LISTENING_NOTIFICATION_REQUEST) {
            if (grantResults.length > 0 && grantResults[0] == PackageManager.PERMISSION_GRANTED) {
                setCallsWithoutMessages(true);
            } else {
                callListeningStatus.setText(R.string.call_listening_notifications_required);
            }
        }
    }

    private void startScan() {
        BarcodeView camera = new BarcodeView(this);
        camera.setDecoderFactory(new DefaultDecoderFactory(Collections.singletonList(BarcodeFormat.QR_CODE)));
        AlertDialog dialog = new AlertDialog.Builder(this)
            .setTitle(scanningSetup ? R.string.scan_setup : R.string.scan_qr)
            .setMessage(scanningSetup ? R.string.setup_scan_prompt : R.string.scan_prompt)
            .setView(camera)
            .setNegativeButton(android.R.string.cancel, null)
            .create();
        dialog.getWindow().setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE);
        scannerDialog = dialog;
        dialog.setOnDismissListener(ignored -> {
            camera.pause();
            if (scannerDialog == dialog) scannerDialog = null;
        });
        camera.addStateListener(new CameraPreview.StateListener() {
            @Override public void previewSized() {}
            @Override public void previewStarted() {}
            @Override public void previewStopped() {}
            @Override public void cameraClosed() {}
            @Override public void cameraError(Exception error) {
                if (scannerDialog != dialog || !dialog.isShowing()) return;
                dialog.dismiss();
                status.setText(getString(R.string.camera_error, error.getMessage()));
            }
        });
        camera.decodeSingle(result -> {
            if (scannerDialog != dialog || !dialog.isShowing()) return;
            try {
                if (scanningSetup) {
                    dialog.dismiss();
                    importSetup(result.getText());
                    return;
                }
                if (InviteQr.isInvite(result.getText())) {
                    InviteQr invite = InviteQr.decode(result.getText());
                    dialog.dismiss();
                    acceptInvitation(invite);
                    return;
                }
                KeyQr.SharedKey shared = KeyQr.decode(result.getText());
                dialog.dismiss();
                acceptSharedKey(shared);
                return;
            } catch (IllegalArgumentException error) {
                status.setText(scanningSetup ? R.string.invalid_setup : R.string.invalid_qr);
            }
            dialog.dismiss();
        });
        dialog.show();
        camera.getLayoutParams().height = dp(320);
        camera.resume();
    }

    void acceptSharedKey(KeyQr.SharedKey shared) {
        if (appData == null) {
            status.setText(R.string.settings_load_failed);
            return;
        }
        peerAddress.setText(shared.address == null ? "" : shared.address);
        status.setText(shared.address == null ? R.string.qr_scanned_key_only : R.string.qr_scanned);
        try {
            JSONArray contacts = appData.has("contacts") ? appData.getJSONArray("contacts") : new JSONArray();
            for (int i = 0; i < contacts.length(); i++) {
                JSONObject contact = contacts.getJSONObject(i);
                if (contact.getString("key").equalsIgnoreCase(shared.key)) {
                    editContact(i, contact.getString("alias"), shared.key, null, shared.invitation);
                    return;
                }
            }
            editContact(-1, "", shared.key, null, shared.invitation);
        } catch (JSONException error) {
            Log.e("TabulaRemus", "Could not load scanned contact", error);
            status.setText(R.string.settings_load_failed);
        }
    }

    void acceptInvitation(InviteQr invite) {
        if (appData == null) {
            status.setText(R.string.settings_load_failed);
            return;
        }
        String current = appData.optString("setup", "");
        if (!current.isEmpty() && !current.equals(invite.setup.encode())) {
            new AlertDialog.Builder(this)
                .setTitle(R.string.invite_replace_title)
                .setMessage(R.string.invite_replace_message)
                .setPositiveButton(R.string.invite_replace,
                    (dialog, which) -> editInvitedContact(invite))
                .setNegativeButton(android.R.string.cancel, null)
                .show();
        } else {
            editInvitedContact(invite);
        }
    }

    private void editInvitedContact(InviteQr invite) {
        try {
            JSONArray contacts = appData.has("contacts") ? appData.getJSONArray("contacts") : new JSONArray();
            for (int i = 0; i < contacts.length(); i++) {
                JSONObject contact = contacts.getJSONObject(i);
                if (contact.getString("key").equalsIgnoreCase(invite.key)) {
                    editContact(i, contact.getString("alias"), invite.key, invite.setup);
                    return;
                }
            }
            editContact(-1, "", invite.key, invite.setup);
        } catch (JSONException error) {
            Log.e("TabulaRemus", "Could not load invited contact", error);
            status.setText(R.string.settings_load_failed);
        }
    }

    private void addMessage(String text) {
        if (messages.size() == 50) messages.removeFirst();
        messages.addLast(text);
        StringBuilder builder = new StringBuilder();
        for (String line : messages) {
            if (builder.length() != 0) builder.append("\n\n");
            builder.append(line);
        }
        transcript.setText(builder.toString());
    }

    private void loadHistory(String peer, long current, long before, boolean older) {
        historyBefore = before;
        viewingOlderHistory = older;
        olderMessages.setEnabled(false);
        latestMessages.setEnabled(false);
        Context context = getApplicationContext();
        historyWorker.execute(() -> {
            try (ConversationStore store = new ConversationStore(context)) {
                ConversationStore.Page page = store.load(peer, before);
                runOnUiThread(() -> {
                    if (generation == current && !isFinishing() && !isDestroyed()) showHistory(page, older);
                });
            } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException | IllegalStateException error) {
                Log.e("TabulaRemus", "Could not load conversation history", error);
                runOnUiThread(() -> {
                    if (generation == current && !isFinishing() && !isDestroyed()) {
                        historyWarning.setText(R.string.history_load_failed);
                    }
                });
            }
        });
    }

    private void saveMessage(String peer, long current, boolean own, String text, Runnable completed) {
        Context context = getApplicationContext();
        historyWorker.execute(() -> {
            ConversationStore.Page page = null;
            boolean saved = false;
            try (ConversationStore store = new ConversationStore(context)) {
                store.append(peer, own, text);
                saved = true;
                page = store.load(peer, Long.MAX_VALUE);
            } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException | IllegalStateException error) {
                Log.e("TabulaRemus", saved ? "Could not reload conversation history" : "Could not save message", error);
            }
            ConversationStore.Page result = page;
            boolean wasSaved = saved;
            runOnUiThread(() -> {
                if (generation != current || isFinishing() || isDestroyed()) return;
                if (result != null) {
                    historyBefore = Long.MAX_VALUE;
                    viewingOlderHistory = false;
                    showHistory(result, false);
                    if (chatsPanel.getVisibility() == View.VISIBLE && appData != null) refreshChats();
                } else {
                    addMessage(getString(own ? R.string.own_message : R.string.peer_message, text));
                    historyWarning.setText(wasSaved ? R.string.history_load_failed : R.string.history_save_failed);
                }
                if (completed != null) completed.run();
            });
        });
    }

    private void showHistory(ConversationStore.Page page, boolean older) {
        long expiryRequest = ++historyExpiryRequest;
        long expiresAt = Long.MAX_VALUE;
        messages.clear();
        transcript.setText(R.string.no_messages);
        for (ConversationStore.Entry entry : page.entries) {
            String line = getString(entry.own ? R.string.own_message : R.string.peer_message, entry.text);
            if (entry.delivery == ConversationStore.Entry.QUEUED) {
                line += getString(R.string.message_queued);
            } else if (entry.delivery == ConversationStore.Entry.DELIVERED) {
                line += getString(R.string.message_delivered);
            } else if (entry.delivery == ConversationStore.Entry.READ) {
                line += getString(R.string.message_read);
            } else if (entry.delivery == ConversationStore.Entry.EXPIRED) {
                line += getString(R.string.message_expired);
            } else if (entry.delivery == ConversationStore.Entry.UNKNOWN) {
                line += getString(R.string.message_delivery_unknown);
            }
            addMessage(line);
            if (entry.delivery == ConversationStore.Entry.QUEUED && entry.expiresAt > 0) {
                expiresAt = Math.min(expiresAt, entry.expiresAt);
            }
        }
        oldestMessage = page.oldest;
        olderMessages.setEnabled(page.hasOlder);
        latestMessages.setEnabled(older);
        if (resumed && messagesPanel.getVisibility() == View.VISIBLE && !page.entries.isEmpty()) {
            queueReadReceipts(peerKey, generation, page.entries);
            if (expiresAt != Long.MAX_VALUE) {
                long current = generation;
                String peer = peerKey;
                main.postDelayed(() -> {
                    if (historyExpiryRequest == expiryRequest && generation == current && resumed
                            && messagesPanel.getVisibility() == View.VISIBLE) {
                        loadHistory(peer, current, historyBefore, viewingOlderHistory);
                    }
                }, Math.max(0, expiresAt - System.currentTimeMillis()));
            }
        }
    }

    private void queueReadReceipts(String peer, long current, List<ConversationStore.Entry> entries) {
        Context context = getApplicationContext();
        historyWorker.execute(() -> {
            try {
                if (!new java.io.File(context.getFilesDir(), "identity.v1").exists()) {
                    throw new IOException("Device identity is unavailable");
                }
                byte[] privateKey = new IdentityStore(context).loadOrCreate();
                RemusConnection identity;
                try {
                    identity = new RemusConnection(new CallListeningService.IdentityListener(), privateKey);
                } finally {
                    Arrays.fill(privateKey, (byte) 0);
                }
                try (identity; ConversationStore store = new ConversationStore(context)) {
                    store.queueReadReceipts(peer, entries, identity, System.currentTimeMillis());
                }
            } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException
                    | IllegalStateException error) {
                Log.e("TabulaRemus", "Could not queue read receipts", error);
                runOnUiThread(() -> {
                    if (generation == current && !isFinishing() && !isDestroyed()) {
                        historyWarning.setText(R.string.history_save_failed);
                    }
                });
            }
        });
    }

    private static String hex(byte[] bytes) {
        StringBuilder out = new StringBuilder(bytes.length * 2);
        for (byte value : bytes) out.append(String.format(Locale.ROOT, "%02x", value & 0xff));
        return out.toString();
    }

    private byte[] parseKey(String value) throws IOException {
        String input = value.replaceAll("\\s", "");
        if (input.length() != 64) throw new IOException(getString(R.string.key_length));
        byte[] key = new byte[32];
        for (int i = 0; i < key.length; i++) {
            int high = Character.digit(input.charAt(i * 2), 16);
            int low = Character.digit(input.charAt(i * 2 + 1), 16);
            if (high < 0 || low < 0) throw new IOException(getString(R.string.key_hex));
            key[i] = (byte) ((high << 4) | low);
        }
        return key;
    }

    private Inet4Address parseAddress(String value) throws IOException {
        String[] parts = value.trim().split("\\.", -1);
        if (parts.length != 4) throw new IOException(getString(R.string.invalid_address));
        byte[] bytes = new byte[4];
        for (int i = 0; i < 4; i++) {
            if (!parts[i].matches("[0-9]{1,3}")) throw new IOException(getString(R.string.invalid_address));
            int octet = Integer.parseInt(parts[i]);
            if (octet > 255) throw new IOException(getString(R.string.invalid_address));
            bytes[i] = (byte) octet;
        }
        return (Inet4Address) InetAddress.getByAddress(bytes);
    }

    private static boolean sameSubnet(Inet4Address left, Inet4Address right, int prefix) {
        byte[] a = left.getAddress();
        byte[] b = right.getAddress();
        for (int i = 0; i < prefix; i++) {
            int bit = 7 - (i % 8);
            if (((a[i / 8] >> bit) & 1) != ((b[i / 8] >> bit) & 1)) return false;
        }
        return true;
    }

    private Wifi wifi() throws IOException {
        ConnectivityManager manager = (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
        for (Network network : manager.getAllNetworks()) {
            NetworkCapabilities capabilities = manager.getNetworkCapabilities(network);
            LinkProperties properties = manager.getLinkProperties(network);
            if (capabilities == null || properties == null
                    || !capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) continue;
            for (LinkAddress link : properties.getLinkAddresses()) {
                InetAddress address = link.getAddress();
                if (address instanceof Inet4Address && !address.isLoopbackAddress()
                        && !address.isLinkLocalAddress() && link.getPrefixLength() > 0) {
                    return new Wifi(network, (Inet4Address) address, link.getPrefixLength());
                }
            }
        }
        throw new IOException(getString(R.string.wifi_unavailable));
    }

    private static final class Wifi {
        final Network network;
        final Inet4Address address;
        final int prefix;
        Wifi(Network network, Inet4Address address, int prefix) {
            this.network = network;
            this.address = address;
            this.prefix = prefix;
        }
    }

    @Override
    protected void onDestroy() {
        cancelAutomaticRetry();
        unregisterReceiver(callEndedReceiver);
        if (contactDialog != null) contactDialog.dismiss();
        if (qrDialog != null) qrDialog.dismiss();
        boolean serviceOwnsConnection = activeCallService != null && activeCallService.hasCall()
            && activeCallService.connection() == connection;
        if (activeCallService != null) {
            activeCallService.setObserver(null);
            activeCallService.clearReady();
        }
        if (activeCallBound) {
            unbindService(activeCallBinding);
            activeCallBound = false;
        }
        if (serviceOwnsConnection) {
            connection = null;
            callId = null;
        } else if (startingOutgoingCall) {
            callId = null;
        } else {
            endCall(false, getString(R.string.call_ended));
        }
        ++generation;
        closeConnection();
        networkWorker.shutdownNow();
        sender.shutdownNow();
        connectionCloser.shutdown();
        super.onDestroy();
    }

    @Override
    protected void onPause() {
        resumed = false;
        main.removeCallbacks(automaticRetry);
        if (activeCallService != null) activeCallService.setObserver(null);
        invalidateCallAlertRequest();
        if (pendingIncomingCall != null) {
            ignorePendingIncomingCall();
            callStatus.setText(R.string.call_background);
            updateCallButtons();
        }
        boolean serviceOwnsCall = activeCallService != null && activeCallService.hasCall()
            && activeCallService.connection() == connection;
        if (callId != null && !waitingForMicrophone && !startingOutgoingCall
                && !serviceOwnsCall && pendingServiceCall == null) {
            endCall(true, getString(R.string.call_background));
        }
        if (scannerDialog != null) scannerDialog.dismiss();
        super.onPause();
    }

    @Override
    protected void onResume() {
        super.onResume();
        resumed = true;
        armAutomaticRetry();
        Intent notification = activeCallBindingPending ? null : pendingNotification;
        if (notification != null) pendingNotification = null;
        if (activeCallService != null) {
            activeCallService.setObserver(activeCallObserver);
            if (activeCallService.hasCall()) restoreActiveCall();
            else if (callId != null && !startingOutgoingCall && !waitingForMicrophone
                    && !preparingCall && pendingServiceCall == null) {
                String reason = activeCallService.endedReason();
                endCall(false, reason == null ? getString(R.string.call_connection_lost) : reason);
            }
        }
        if (notification != null) {
            pendingNotification = notification;
            openPendingNotification();
        }
        if (microphoneGrantedPending && waitingForMicrophone) beginCall();
        if (messagesPanel.getVisibility() == View.VISIBLE && contactAlias(peerKey) != null) {
            loadHistory(peerKey, generation, historyBefore, viewingOlderHistory);
        }
        if (deliveryEnabled() || callsWithoutMessages()) {
            startDelivery();
            requestDefaultDeliveryNotifications();
        }
    }
}
