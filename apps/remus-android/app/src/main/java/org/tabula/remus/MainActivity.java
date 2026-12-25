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
import android.content.res.ColorStateList;
import android.database.sqlite.SQLiteException;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.Rect;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.StateListDrawable;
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
import android.text.Editable;
import android.text.TextUtils;
import android.text.TextWatcher;
import android.util.Log;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.widget.Button;
import android.widget.EditText;
import android.widget.ImageView;
import android.widget.HorizontalScrollView;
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
import java.text.DateFormat;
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
    private static final int BACKGROUND = Color.rgb(16, 17, 20);
    private static final int PANEL = Color.rgb(23, 25, 30);
    private static final int HOVER = Color.rgb(46, 50, 59);
    private static final int INK = Color.rgb(236, 234, 228);
    private static final int SECONDARY = Color.rgb(163, 168, 179);
    private static final int INACTIVE = Color.rgb(90, 96, 109);
    private static final int ACCENT = Color.rgb(212, 154, 66);
    private static final int CAMERA_REQUEST = 1;
    private static final int MICROPHONE_REQUEST = 2;
    private static final int DELIVERY_NOTIFICATION_REQUEST = 3;
    private static final int DEFAULT_DELIVERY_NOTIFICATION_REQUEST = 4;
    private static final int CALL_LISTENING_NOTIFICATION_REQUEST = 5;
    static final String DELIVERY_NOTIFICATION_ASKED = "backgroundNotificationPermissionAsked";
    private static final long CALL_TIMEOUT_MS = 45_000;
    private static final long CONNECTION_RETRY_MS = 10_000;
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
    private boolean automaticNetworkInvalidated;
    private boolean networkCallbackRegistered;
    private final ConnectivityManager.NetworkCallback networkCallback = new ConnectivityManager.NetworkCallback() {
        @Override public void onAvailable(Network network) {
            main.post(MainActivity.this::reconcileAutomaticNetwork);
        }
        @Override public void onCapabilitiesChanged(Network network, NetworkCapabilities capabilities) {
            main.post(MainActivity.this::reconcileAutomaticNetwork);
        }
        @Override public void onLost(Network network) {
            main.post(() -> {
                if (automaticRelay && network.equals(callNetwork)) automaticNetworkInvalidated = true;
            });
        }
    };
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
    private LinearLayout callHistoryList;
    private LinearLayout contactsPanel;
    private LinearLayout socialPanel;
    private LinearLayout socialList;
    private EditText socialMessage;
    private Button socialPost;
    private boolean postingSocial;
    private long socialRevision;
    private LinearLayout settingsPanel;
    private LinearLayout contactsList;
    private LinearLayout chatsList;
    private Button chatsTab;
    private Button callsTab;
    private Button contactsTab;
    private Button socialTab;
    private Button settingsTab;
    private HorizontalScrollView tabTrack;
    private View chatsUnderline;
    private View callsUnderline;
    private View contactsUnderline;
    private View socialUnderline;
    private LinearLayout currentPanel;
    private LinearLayout actionBar;
    private EditText search;
    private Button primaryAction;
    private float touchStartX;
    private float touchStartY;
    private boolean trackSwipeCandidate;
    private ScrollView contentScroll;
    private TextView selectedContact;
    private JSONObject appData;
    private Button deliveryToggle;
    private TextView deliveryStatus;
    private Button callListeningToggle;
    private TextView callListeningStatus;
    private Button callHistoryToggle;
    private TextView callHistoryStatus;
    private long callHistoryRevision;
    private final Runnable expireCallHistory = () -> {
        if (resumed && currentPanel == callsPanel && appData != null) refreshCallHistory();
    };
    private final Runnable expireSocial = () -> {
        if (resumed && appData != null) refreshSocial();
    };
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
                reconcileAutomaticNetwork();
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
        @Override public void onCallHistoryError() { status.setText(R.string.call_history_save_failed); }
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
            if (ActiveCallService.ACTION_CALL_HISTORY_CHANGED.equals(intent.getAction())) {
                if (intent.getBooleanExtra(CallHistoryEvents.EXTRA_ERROR, false)) {
                    status.setText(R.string.call_history_save_failed);
                    return;
                }
                refreshCallHistory();
                return;
            }
            if (BackgroundDeliveryListener.ACTION_HISTORY_CHANGED.equals(intent.getAction())) {
                String peer = intent.getStringExtra(BackgroundDeliveryListener.EXTRA_PEER);
                if (peer != null && peer.equalsIgnoreCase(peerKey)) {
                    loadHistory(peerKey, generation, historyBefore, viewingOlderHistory);
                }
                if (chatsPanel.getVisibility() == View.VISIBLE && appData != null) refreshChats();
                if (socialPanel.getVisibility() == View.VISIBLE && appData != null) refreshSocial();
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
        if (!BuildConfig.ALLOW_SCREEN_CAPTURE) {
            getWindow().setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE);
        }
        getWindow().setStatusBarColor(BACKGROUND);
        getWindow().setNavigationBarColor(BACKGROUND);
        buildInterface();
        resetConnection();
        loadAppData();
        registerCallEvents();
        try {
            ((ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE))
                .registerDefaultNetworkCallback(networkCallback);
            networkCallbackRegistered = true;
        } catch (SecurityException error) {
            Log.w("TabulaRemus", "Could not monitor network changes; using timed retries", error);
        }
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
        callEvents.addAction(ActiveCallService.ACTION_CALL_HISTORY_CHANGED);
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
        view.setTextColor(INK);
        view.setTextSize(size);
        view.setPadding(0, dp(7), 0, dp(7));
        return view;
    }

    private Button button(String text) {
        Button view = new Button(this);
        view.setText(text);
        view.setTextColor(new ColorStateList(
            new int[][]{new int[]{-android.R.attr.state_enabled}, new int[]{}},
            new int[]{SECONDARY, INK}));
        view.setAllCaps(false);
        view.setBackground(pressBackground(PANEL));
        view.setMinHeight(dp(48));
        view.setElevation(0);
        return view;
    }

    private GradientDrawable surface(int color, int border) {
        GradientDrawable shape = new GradientDrawable();
        shape.setColor(color);
        shape.setCornerRadius(0);
        if (border != Color.TRANSPARENT) shape.setStroke(dp(1), border);
        return shape;
    }

    private StateListDrawable pressBackground(int color) {
        StateListDrawable states = new StateListDrawable();
        states.addState(new int[]{android.R.attr.state_pressed}, surface(color, INK));
        states.addState(new int[]{android.R.attr.state_focused}, surface(color, INK));
        states.addState(new int[]{}, surface(color, HOVER));
        return states;
    }

    private EditText field(String hint, int inputType) {
        EditText view = new EditText(this);
        view.setSingleLine(true);
        view.setTextColor(INK);
        view.setHintTextColor(SECONDARY);
        view.setHint(hint);
        view.setTextSize(15);
        view.setInputType(inputType);
        return view;
    }

    private void buildInterface() {
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(BACKGROUND);
        root.setPadding(dp(16), dp(8), dp(16), dp(8));
        root.setOnApplyWindowInsetsListener((view, insets) -> {
            view.setPadding(dp(16) + insets.getSystemWindowInsetLeft(),
                dp(8) + insets.getSystemWindowInsetTop(),
                dp(16) + insets.getSystemWindowInsetRight(),
                dp(8) + insets.getSystemWindowInsetBottom());
            return insets;
        });
        setContentView(root);

        LinearLayout header = new LinearLayout(this);
        header.setGravity(Gravity.CENTER_VERTICAL);
        TextView title = label(getString(R.string.title).toUpperCase(Locale.getDefault()), 12);
        title.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        title.setTextColor(SECONDARY);
        header.addView(title, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1));
        settingsTab = button(getString(R.string.settings));
        settingsTab.setBackgroundColor(Color.TRANSPARENT);
        settingsTab.setTextColor(SECONDARY);
        settingsTab.setOnClickListener(v -> showPanel(settingsPanel));
        header.addView(settingsTab, new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, dp(48)));
        root.addView(header);
        status = label(getString(R.string.starting), 12);
        status.setTextColor(SECONDARY);
        root.addView(status);
        tabTrack = new HorizontalScrollView(this);
        tabTrack.setHorizontalScrollBarEnabled(false);
        tabTrack.setFillViewport(false);
        LinearLayout tabs = new LinearLayout(this);
        chatsTab = trackButton(getString(R.string.messages_tab));
        callsTab = trackButton(getString(R.string.calls_tab));
        contactsTab = trackButton(getString(R.string.contacts_tab));
        socialTab = trackButton(getString(R.string.social_tab));
        chatsUnderline = addTrackTab(tabs, chatsTab);
        callsUnderline = addTrackTab(tabs, callsTab);
        contactsUnderline = addTrackTab(tabs, contactsTab);
        socialUnderline = addTrackTab(tabs, socialTab);
        tabTrack.addView(tabs);
        root.addView(tabTrack);
        chatsTab.setOnClickListener(v -> showPanel(chatsPanel));
        callsTab.setOnClickListener(v -> showPanel(callsPanel));
        contactsTab.setOnClickListener(v -> showPanel(contactsPanel));
        socialTab.setOnClickListener(v -> showPanel(socialPanel));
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
        socialPanel = panel();
        settingsPanel = panel();
        content.addView(chatsPanel);
        content.addView(messagesPanel);
        content.addView(callsPanel);
        content.addView(contactsPanel);
        content.addView(socialPanel);
        content.addView(settingsPanel);
        actionBar = new LinearLayout(this);
        actionBar.setGravity(Gravity.CENTER_VERTICAL);
        actionBar.setPadding(0, dp(8), 0, 0);
        search = field("", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        search.setImeOptions(EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING);
        search.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        search.setTextSize(13);
        search.setBackgroundColor(Color.TRANSPARENT);
        actionBar.addView(search, new LinearLayout.LayoutParams(0, dp(48), 1));
        primaryAction = button("");
        primaryAction.setBackground(pressBackground(ACCENT));
        primaryAction.setTextColor(BACKGROUND);
        primaryAction.setTextSize(12);
        actionBar.addView(primaryAction, new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, dp(48)));
        root.addView(actionBar);

        chatsList = panel();
        chatsPanel.addView(chatsList);

        socialPanel.addView(label(getString(R.string.social_notice), 13));
        socialMessage = field(getString(R.string.social_hint), InputType.TYPE_CLASS_TEXT
            | InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
        socialMessage.setSingleLine(false);
        socialMessage.setMinLines(3);
        socialMessage.setMaxLines(6);
        socialMessage.setImeOptions(EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING);
        socialMessage.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        socialPanel.addView(socialMessage);
        socialPost = button(getString(R.string.social_publish));
        socialPost.setOnClickListener(v -> publishSocial());
        socialPanel.addView(socialPost);
        socialList = panel();
        socialPanel.addView(socialList);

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
        callHistoryStatus = label("", 13);
        settingsPanel.addView(callHistoryStatus);
        callHistoryToggle = button("");
        callHistoryToggle.setOnClickListener(v -> toggleCallHistory());
        settingsPanel.addView(callHistoryToggle);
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
        Button enterCode = button(getString(R.string.enter_contact_code));
        enterCode.setOnClickListener(v -> enterContactCode());
        contactsPanel.addView(enterCode);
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
        callHistoryList = panel();
        callsPanel.addView(callHistoryList);
        search.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence value, int start, int count, int after) {}
            @Override public void onTextChanged(CharSequence value, int start, int before, int count) {
                if (appData == null) return;
                if (currentPanel == chatsPanel) refreshChats();
                if (currentPanel == contactsPanel) {
                    try {
                        refreshContacts();
                    } catch (JSONException error) {
                        Log.e("TabulaRemus", "Could not filter contacts", error);
                        status.setText(R.string.settings_load_failed);
                    }
                }
            }
            @Override public void afterTextChanged(Editable value) {}
        });
        showPanel(contactsPanel);
        updateCallButtons();
    }

    private Button trackButton(String text) {
        Button tab = button(text);
        tab.setBackgroundColor(Color.TRANSPARENT);
        tab.setTextSize(32);
        tab.setMinWidth(0);
        tab.setPadding(0, 0, dp(26), 0);
        tab.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        return tab;
    }

    private View addTrackTab(LinearLayout track, Button button) {
        LinearLayout item = panel();
        item.addView(button, new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, dp(56)));
        View underline = new View(this);
        item.addView(underline, new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, dp(3)));
        track.addView(item);
        return underline;
    }

    private LinearLayout panel() {
        LinearLayout panel = new LinearLayout(this);
        panel.setOrientation(LinearLayout.VERTICAL);
        return panel;
    }

    private void showPanel(LinearLayout selected) {
        if (selected != callsPanel) main.removeCallbacks(expireCallHistory);
        invalidateCallAlertRequest();
        if (selected != callsPanel && pendingIncomingCall != null) {
            ignorePendingIncomingCall();
            callStatus.setText(R.string.call_cancelled);
            updateCallButtons();
        }
        currentPanel = selected;
        search.setText("");
        chatsPanel.setVisibility(selected == chatsPanel ? View.VISIBLE : View.GONE);
        messagesPanel.setVisibility(selected == messagesPanel ? View.VISIBLE : View.GONE);
        callsPanel.setVisibility(selected == callsPanel ? View.VISIBLE : View.GONE);
        contactsPanel.setVisibility(selected == contactsPanel ? View.VISIBLE : View.GONE);
        socialPanel.setVisibility(selected == socialPanel ? View.VISIBLE : View.GONE);
        settingsPanel.setVisibility(selected == settingsPanel ? View.VISIBLE : View.GONE);
        selectedContact.setVisibility(selected == messagesPanel || selected == callsPanel ? View.VISIBLE : View.GONE);
        updateTab(chatsTab, selected == chatsPanel || selected == messagesPanel);
        updateTab(contactsTab, selected == contactsPanel);
        updateTab(callsTab, selected == callsPanel);
        updateTab(socialTab, selected == socialPanel);
        chatsUnderline.setBackgroundColor(selected == chatsPanel || selected == messagesPanel ? ACCENT : HOVER);
        callsUnderline.setBackgroundColor(selected == callsPanel ? ACCENT : HOVER);
        contactsUnderline.setBackgroundColor(selected == contactsPanel ? ACCENT : HOVER);
        socialUnderline.setBackgroundColor(selected == socialPanel ? ACCENT : HOVER);
        Button activeTab = selected == socialPanel ? socialTab
            : selected == contactsPanel ? contactsTab
            : selected == callsPanel ? callsTab : chatsTab;
        if (selected != settingsPanel) {
            tabTrack.post(() -> {
                if (!isFinishing() && !isDestroyed() && currentPanel == selected) {
                    tabTrack.smoothScrollTo(((View) activeTab.getParent()).getLeft(), 0);
                }
            });
        }
        boolean showActions = selected == chatsPanel || selected == callsPanel || selected == contactsPanel;
        actionBar.setVisibility(showActions ? View.VISIBLE : View.GONE);
        if (selected == chatsPanel) {
            search.setHint(R.string.search_messages);
            primaryAction.setText(R.string.new_message);
            primaryAction.setOnClickListener(v -> showPanel(contactsPanel));
        } else if (selected == callsPanel) {
            search.setVisibility(View.INVISIBLE);
            primaryAction.setText(R.string.new_call);
            primaryAction.setOnClickListener(v -> showPanel(contactsPanel));
        } else if (selected == contactsPanel) {
            search.setHint(R.string.search_contacts);
            primaryAction.setText(R.string.new_contact);
            primaryAction.setOnClickListener(v -> { scanningSetup = false; requestScan(); });
        }
        if (selected != callsPanel) search.setVisibility(View.VISIBLE);
        if (selected == chatsPanel && appData != null) refreshChats();
        if (selected == callsPanel && appData != null) refreshCallHistory();
        if (selected == socialPanel && appData != null) refreshSocial();
        contentScroll.scrollTo(0, 0);
    }

    private void publishSocial() {
        if (postingSocial) return;
        if (appData == null) {
            status.setText(R.string.settings_load_failed);
            return;
        }
        if (!deliveryEnabled()) {
            status.setText(R.string.social_delivery_disabled);
            return;
        }
        String text = socialMessage.getText().toString();
        if (text.trim().isEmpty()) {
            status.setText(R.string.social_empty_post);
            return;
        }
        final Map<String, String> contacts;
        try {
            contacts = new LinkedHashMap<>(CallListeningService.contacts(appData));
        } catch (IOException | JSONException error) {
            Log.e("TabulaRemus", "Could not read social recipients", error);
            status.setText(R.string.social_post_failed);
            return;
        }
        RemusConnection live = connection;
        String nativeSocialPeer = null;
        if (live != null && live.isConnected() && live.supportsNativeSocial()) {
            for (String contact : contacts.keySet()) {
                if (contact.equalsIgnoreCase(peerKey)) {
                    nativeSocialPeer = contact;
                    break;
                }
            }
        }
        postingSocial = true;
        socialPost.setEnabled(false);
        Context context = getApplicationContext();
        String directPeer = nativeSocialPeer;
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
                    long timestamp = System.currentTimeMillis();
                    SocialDelivery.queue(identity, store, contacts, text, timestamp, directPeer);
                    if (directPeer != null) {
                        if (live == null) throw new IOException("The native contact is no longer connected");
                        live.sendNativeSocial(timestamp, text);
                    }
                }
                if (live != null) live.requestLiveDelivery();
                runOnUiThread(() -> {
                    if (isFinishing() || isDestroyed()) return;
                    postingSocial = false;
                    socialPost.setEnabled(true);
                    if (socialMessage.getText().toString().equals(text)) socialMessage.setText("");
                    status.setText(directPeer == null ? R.string.social_queued : R.string.social_live_and_queued);
                    refreshSocial();
                });
            } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException
                    | IllegalStateException error) {
                Log.e("TabulaRemus", "Could not queue social post", error);
                runOnUiThread(() -> {
                    if (isFinishing() || isDestroyed()) return;
                    postingSocial = false;
                    socialPost.setEnabled(true);
                    status.setText(R.string.social_post_failed);
                });
            }
        });
    }

    private void refreshSocial() {
        main.removeCallbacks(expireSocial);
        long revision = ++socialRevision;
        Context context = getApplicationContext();
        historyWorker.execute(() -> {
            try (ConversationStore store = new ConversationStore(context)) {
                List<ConversationStore.SocialPost> posts = store.socialPosts(System.currentTimeMillis());
                runOnUiThread(() -> {
                    if (revision != socialRevision || isFinishing() || isDestroyed()) return;
                    socialList.removeAllViews();
                    DateFormat date = DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT);
                    long now = System.currentTimeMillis();
                    long nextExpiry = Long.MAX_VALUE;
                    int shown = 0;
                    for (ConversationStore.SocialPost post : posts) {
                        if (post.created <= Long.MAX_VALUE - ConversationStore.SOCIAL_RETENTION_MS) {
                            nextExpiry = Math.min(nextExpiry, post.created + ConversationStore.SOCIAL_RETENTION_MS);
                        }
                        String alias = post.author.equalsIgnoreCase(ownKey)
                            ? getString(R.string.social_you) : contactAlias(post.author);
                        if (alias == null || ConversationStore.socialExpired(post.created, now)) continue;
                        LinearLayout row = panel();
                        row.setPadding(dp(16), dp(8), dp(16), dp(8));
                        row.setBackgroundColor(PANEL);
                        row.addView(label(alias, 15));
                        TextView time = label(date.format(new java.util.Date(post.created)), 12);
                        time.setTextColor(SECONDARY);
                        row.addView(time);
                        row.addView(label(post.text, 15));
                        socialList.addView(row);
                        socialList.addView(divider());
                        shown++;
                    }
                    if (shown == 0) socialList.addView(label(getString(R.string.social_empty), 13));
                    if (nextExpiry != Long.MAX_VALUE && resumed) {
                        long delay = nextExpiry <= now ? 1 : Math.min(nextExpiry - now, 60_000);
                        main.postDelayed(expireSocial, delay);
                    }
                });
            } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException error) {
                Log.e("TabulaRemus", "Could not load social posts", error);
                runOnUiThread(() -> {
                    if (revision != socialRevision || isFinishing() || isDestroyed()) return;
                    socialList.removeAllViews();
                    socialList.addView(label(getString(R.string.social_load_failed), 13));
                });
            }
        });
    }

    private void updateTab(Button tab, boolean selected) {
        tab.setSelected(selected);
        tab.setTypeface(Typeface.DEFAULT, Typeface.NORMAL);
        tab.setTextColor(selected ? INK : INACTIVE);
    }

    @Override public boolean dispatchTouchEvent(MotionEvent event) {
        if (event.getActionMasked() == MotionEvent.ACTION_DOWN && contentScroll != null) {
            Rect bounds = new Rect();
            trackSwipeCandidate = contentScroll.getGlobalVisibleRect(bounds)
                && bounds.contains((int) event.getRawX(), (int) event.getRawY());
            touchStartX = event.getRawX();
            touchStartY = event.getRawY();
        }
        boolean handled = super.dispatchTouchEvent(event);
        if (event.getActionMasked() == MotionEvent.ACTION_UP && trackSwipeCandidate) {
            trackSwipeCandidate = false;
            float dx = event.getRawX() - touchStartX;
            float dy = event.getRawY() - touchStartY;
            if (Math.abs(dx) >= dp(80) && Math.abs(dx) > Math.abs(dy) * 1.5f
                    && pendingIncomingCall == null) {
                if (dx < 0 && currentPanel == chatsPanel) showPanel(callsPanel);
                else if (dx < 0 && currentPanel == callsPanel) showPanel(contactsPanel);
                else if (dx < 0 && currentPanel == contactsPanel) showPanel(socialPanel);
                else if (dx > 0 && currentPanel == socialPanel) showPanel(contactsPanel);
                else if (dx > 0 && currentPanel == contactsPanel) showPanel(callsPanel);
                else if (dx > 0 && currentPanel == callsPanel) showPanel(chatsPanel);
                else return handled;
                return true;
            }
        } else if (event.getActionMasked() == MotionEvent.ACTION_CANCEL) {
            trackSwipeCandidate = false;
        }
        return handled;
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
            if (appData.has(CallHistoryStore.ENABLED)) appData.getBoolean(CallHistoryStore.ENABLED);
            if (appData.has("setup")) applySetup(SetupQr.decode(appData.getString("setup")));
            JSONArray contacts = appData.has("contacts") ? appData.getJSONArray("contacts") : new JSONArray();
            for (int i = 0; i < contacts.length(); i++) {
                JSONObject contact = contacts.getJSONObject(i);
                if (contact.getString("alias").trim().isEmpty()) throw new JSONException("Empty contact alias");
                parseKey(contact.getString("key"));
            }
            refreshContacts();
            updateDeliveryControls();
            updateCallHistoryControls();
            refreshCallHistory();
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

    private boolean callHistoryEnabled() {
        return appData != null && appData.optBoolean(CallHistoryStore.ENABLED, false);
    }

    private void updateCallHistoryControls() {
        boolean enabled = callHistoryEnabled();
        callHistoryToggle.setText(enabled ? R.string.call_history_disable : R.string.call_history_enable);
        callHistoryStatus.setText(enabled ? R.string.call_history_enabled : R.string.call_history_disabled);
    }

    private void toggleCallHistory() {
        if (appData == null) {
            status.setText(R.string.settings_load_failed);
            return;
        }
        synchronized (CallHistoryEvents.CONSENT_LOCK) {
            try {
                JSONObject updated = new JSONObject(appData.toString());
                updated.put(CallHistoryStore.ENABLED, !callHistoryEnabled());
                if (saveData(updated)) {
                    updateCallHistoryControls();
                    refreshCallHistory();
                }
            } catch (JSONException error) {
                Log.e("TabulaRemus", "Could not update call history preference", error);
                status.setText(R.string.settings_save_failed);
            }
        }
    }

    private void refreshCallHistory() {
        main.removeCallbacks(expireCallHistory);
        boolean enabled = callHistoryEnabled();
        long revision = ++callHistoryRevision;
        callHistoryList.removeAllViews();
        callHistoryList.addView(label(getString(enabled ? R.string.call_history_loading
            : R.string.call_history_disabled), 13));
        Context context = getApplicationContext();
        historyWorker.execute(() -> {
            try (CallHistoryStore store = new CallHistoryStore(context)) {
                List<CallHistoryStore.Entry> entries;
                if (enabled) entries = store.load(System.currentTimeMillis());
                else {
                    store.clear();
                    entries = Collections.emptyList();
                }
                runOnUiThread(() -> {
                    if (revision != callHistoryRevision || isFinishing() || isDestroyed()) return;
                    callHistoryList.removeAllViews();
                    if (!enabled) {
                        callHistoryList.addView(label(getString(R.string.call_history_disabled), 13));
                        return;
                    }
                    callHistoryList.addView(label(getString(R.string.call_history_heading), 13));
                    if (entries.isEmpty()) callHistoryList.addView(label(getString(R.string.call_history_empty), 13));
                    DateFormat date = DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT);
                    long now = System.currentTimeMillis();
                    long nextExpiry = Long.MAX_VALUE;
                    for (CallHistoryStore.Entry entry : entries) {
                        String alias = contactAlias(entry.peer);
                        if (alias == null) alias = getString(R.string.call_history_removed_contact);
                        boolean missed = entry.missed(now);
                        LinearLayout container = new LinearLayout(this);
                        if (missed) {
                            View accent = new View(this);
                            accent.setBackgroundColor(ACCENT);
                            container.addView(accent, new LinearLayout.LayoutParams(dp(3),
                                LinearLayout.LayoutParams.MATCH_PARENT));
                        }
                        LinearLayout row = panel();
                        row.setPadding(dp(16), dp(8), dp(16), dp(8));
                        row.setBackgroundColor(PANEL);
                        row.addView(label(alias, 15));
                        TextView details = label(getString(entry.outgoing ? R.string.call_history_outgoing
                            : R.string.call_history_incoming,
                            date.format(new java.util.Date(entry.time)),
                            getString(missed ? R.string.call_history_missed
                                : entry.state == CallHistoryStore.Entry.PENDING ? R.string.call_history_ringing
                                : entry.state == CallHistoryStore.Entry.ACTIVE ? R.string.call_history_started
                                : entry.connected ? R.string.call_history_connected
                                : R.string.call_history_not_connected)), 13);
                        if (missed) details.setTextColor(ACCENT);
                        row.addView(details);
                        container.addView(row, new LinearLayout.LayoutParams(0,
                            LinearLayout.LayoutParams.WRAP_CONTENT, 1));
                        callHistoryList.addView(container);
                        callHistoryList.addView(divider());
                        if (entry.time <= Long.MAX_VALUE - CallHistoryStore.RETENTION_MS) {
                            nextExpiry = Math.min(nextExpiry, entry.time + CallHistoryStore.RETENTION_MS);
                        }
                        if (entry.state == CallHistoryStore.Entry.PENDING && entry.ringExpires > now) {
                            nextExpiry = Math.min(nextExpiry, entry.ringExpires);
                        }
                    }
                    if (nextExpiry != Long.MAX_VALUE && resumed && currentPanel == callsPanel) {
                        long delay = nextExpiry <= now ? 1 : Math.min(nextExpiry - now, 60_000);
                        main.postDelayed(expireCallHistory, delay);
                    }
                });
            } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException error) {
                Log.e("TabulaRemus", "Could not load or clear call history", error);
                runOnUiThread(() -> {
                    if (isFinishing() || isDestroyed()) return;
                    status.setText(R.string.call_history_load_failed);
                    if (revision == callHistoryRevision) {
                        callHistoryList.removeAllViews();
                        callHistoryList.addView(label(getString(R.string.call_history_load_failed), 13));
                    }
                });
            }
        });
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
        String filter = search.getText().toString().trim().toLowerCase(Locale.ROOT);
        List<Integer> order = contactOrder(contacts);
        LinearLayout pinned = new LinearLayout(this);
        int pinnedShown = 0;
        for (int i : order) {
            JSONObject contact = contacts.getJSONObject(i);
            String alias = contact.getString("alias");
            if (!contact.optBoolean("pinned", false)
                    || !alias.toLowerCase(Locale.ROOT).contains(filter)) continue;
            String key = contact.getString("key");
            SquareContactButton tile = new SquareContactButton(this);
            tile.setText(alias);
            tile.setTextColor(INK);
            tile.setAllCaps(false);
            tile.setTextSize(15);
            tile.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
            tile.setSingleLine(true);
            tile.setEllipsize(TextUtils.TruncateAt.END);
            tile.setGravity(Gravity.BOTTOM | Gravity.START);
            tile.setPadding(dp(10), dp(10), dp(10), dp(10));
            tile.setBackground(pressBackground(PANEL));
            tile.setElevation(0);
            tile.setContentDescription(getString(R.string.open_pinned_contact, alias));
            tile.setOnClickListener(v -> selectContact(alias, key));
            LinearLayout.LayoutParams size = new LinearLayout.LayoutParams(0,
                LinearLayout.LayoutParams.WRAP_CONTENT, 1);
            if (pinnedShown > 0) size.setMarginStart(dp(8));
            pinned.addView(tile, size);
            pinnedShown++;
        }
        if (pinnedShown > 0) {
            TextView heading = label(getString(R.string.pinned_contacts), 12);
            heading.setTextColor(SECONDARY);
            heading.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
            contactsList.addView(heading);
            while (pinnedShown++ < PinnedContacts.LIMIT) {
                View space = new View(this);
                LinearLayout.LayoutParams size = new LinearLayout.LayoutParams(0, 0, 1);
                size.setMarginStart(dp(8));
                pinned.addView(space, size);
            }
            contactsList.addView(pinned);
        }
        int shown = 0;
        if (contacts.length() > 0) {
            TextView heading = label(getString(R.string.all_contacts), 12);
            heading.setTextColor(SECONDARY);
            heading.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
            contactsList.addView(heading);
        }
        for (int i : order) {
            JSONObject contact = contacts.getJSONObject(i);
            String alias = contact.getString("alias");
            if (!alias.toLowerCase(Locale.ROOT).contains(filter)) continue;
            shown++;
            String key = contact.getString("key");
            int index = i;
            LinearLayout row = contactRow(alias);
            Button entry = rowName(alias);
            entry.setOnClickListener(v -> selectContact(alias, key));
            entry.setOnLongClickListener(v -> {
                new AlertDialog.Builder(this).setTitle(alias)
                    .setItems(new String[]{getString(R.string.edit_contact), getString(R.string.delete_contact),
                            getString(contact.optBoolean("pinned", false) ? R.string.unpin_contact : R.string.pin_contact)},
                        (dialog, choice) -> {
                            if (choice == 0) editContact(index, alias, key);
                            else if (choice == 1) deleteContact(index);
                            else setContactPinned(key, !contact.optBoolean("pinned", false));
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
        else if (shown == 0) contactsList.addView(label(getString(R.string.no_search_results), 14));
        else contactsList.addView(label(getString(R.string.contact_instructions), 13));
    }

    private static final class SquareContactButton extends Button {
        SquareContactButton(Context context) {
            super(context);
            setMinWidth(0);
            setMinHeight(0);
        }

        @Override protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
            int width = MeasureSpec.getSize(widthMeasureSpec);
            super.onMeasure(widthMeasureSpec, MeasureSpec.makeMeasureSpec(width, MeasureSpec.EXACTLY));
        }
    }

    private void setContactPinned(String key, boolean pinned) {
        if (appData == null) {
            status.setText(R.string.settings_load_failed);
            return;
        }
        try {
            JSONObject updated = new JSONObject(appData.toString());
            JSONArray contacts = updated.getJSONArray("contacts");
            if (!PinnedContacts.setPinned(contacts, key, pinned)) {
                status.setText(R.string.pinned_contacts_full);
                return;
            }
            if (saveData(updated)) {
                refreshContacts();
                status.setText(pinned ? R.string.contact_pinned : R.string.contact_unpinned);
            }
        } catch (JSONException error) {
            Log.e("TabulaRemus", "Could not update pinned contact", error);
            status.setText(R.string.settings_save_failed);
        }
    }

    static List<Integer> contactOrder(JSONArray contacts) throws JSONException {
        String[] aliases = new String[contacts.length()];
        List<Integer> order = new ArrayList<>();
        for (int i = 0; i < contacts.length(); i++) {
            aliases[i] = contacts.getJSONObject(i).getString("alias");
            order.add(i);
        }
        order.sort((first, second) -> String.CASE_INSENSITIVE_ORDER.compare(aliases[first], aliases[second]));
        return order;
    }

    private LinearLayout contactRow(String alias) {
        LinearLayout row = new LinearLayout(this);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(dp(8), dp(7), dp(8), dp(7));
        row.setBackground(pressBackground(PANEL));
        TextView avatar = label(initial(alias), 18);
        avatar.setGravity(Gravity.CENTER);
        avatar.setPadding(0, 0, 0, 0);
        avatar.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        avatar.setTextColor(BACKGROUND);
        avatar.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        GradientDrawable background = new GradientDrawable();
        background.setColor(ACCENT);
        avatar.setBackground(background);
        LinearLayout.LayoutParams avatarSize = new LinearLayout.LayoutParams(dp(36), dp(36));
        avatarSize.setMarginEnd(dp(10));
        row.addView(avatar, avatarSize);
        return row;
    }

    private String initial(String alias) {
        String name = alias.trim();
        return new String(Character.toChars(name.codePointAt(0))).toUpperCase(Locale.getDefault());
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
        divider.setBackgroundColor(BACKGROUND);
        divider.setLayoutParams(new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, dp(8)));
        return divider;
    }

    private void refreshChats() {
        LinkedHashMap<String, String> aliases = new LinkedHashMap<>();
        String filter = search.getText().toString().trim().toLowerCase(Locale.ROOT);
        try {
            JSONArray contacts = appData.has("contacts") ? appData.getJSONArray("contacts") : new JSONArray();
            for (int i = 0; i < contacts.length(); i++) {
                JSONObject contact = contacts.getJSONObject(i);
                String alias = contact.getString("alias");
                if (alias.toLowerCase(Locale.ROOT).contains(filter)) aliases.put(contact.getString("key"), alias);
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
            Map<String, Integer> unreadCounts = new LinkedHashMap<>();
            try (ConversationStore store = new ConversationStore(context)) {
                for (String key : aliases.keySet()) {
                    ConversationStore.Entry entry = store.latest(key);
                    if (entry != null) {
                        previews.put(key, entry);
                        unreadCounts.put(key, store.unreadCount(key));
                    }
                }
                List<Map.Entry<String, ConversationStore.Entry>> ordered = new ArrayList<>(previews.entrySet());
                ordered.sort((first, second) -> Long.compare(second.getValue().id, first.getValue().id));
                runOnUiThread(() -> {
                    if (revision != contactsRevision || isFinishing() || isDestroyed()
                            || !filter.equals(search.getText().toString().trim().toLowerCase(Locale.ROOT))) return;
                    chatsList.removeAllViews();
                    if (ordered.isEmpty()) chatsList.addView(label(getString(
                        filter.isEmpty() ? R.string.no_chats : R.string.no_search_results), 14));
                    for (Map.Entry<String, ConversationStore.Entry> chat : ordered) {
                        String key = chat.getKey();
                        String alias = aliases.get(key);
                        ConversationStore.Entry last = chat.getValue();
                        int unread = unreadCounts.get(key);
                        LinearLayout row = new LinearLayout(this);
                        row.setGravity(Gravity.CENTER_VERTICAL);
                        row.setPadding(dp(16), dp(8), dp(16), dp(12));
                        row.setBackground(pressBackground(PANEL));
                        if (unread > 0) {
                            View accent = new View(this);
                            accent.setBackgroundColor(ACCENT);
                            LinearLayout.LayoutParams accentSize = new LinearLayout.LayoutParams(dp(3),
                                LinearLayout.LayoutParams.MATCH_PARENT);
                            accentSize.setMarginEnd(dp(8));
                            row.addView(accent, accentSize);
                        }
                        LinearLayout details = panel();
                        Button name = rowName(alias);
                        name.setOnClickListener(v -> selectContact(alias, key));
                        details.addView(name, new LinearLayout.LayoutParams(
                            LinearLayout.LayoutParams.MATCH_PARENT, dp(48)));
                        TextView preview = label(last.own ? getString(R.string.own_message, last.text) : last.text, 13);
                        preview.setTextColor(SECONDARY);
                        preview.setPadding(0, 0, 0, 0);
                        preview.setSingleLine(true);
                        preview.setEllipsize(TextUtils.TruncateAt.END);
                        details.addView(preview);
                        row.addView(details, new LinearLayout.LayoutParams(0,
                            LinearLayout.LayoutParams.WRAP_CONTENT, 1));
                        if (unread > 0) {
                            TextView badge = label(Integer.toString(unread), 12);
                            badge.setGravity(Gravity.CENTER);
                            badge.setTextColor(BACKGROUND);
                            badge.setPadding(dp(4), 0, dp(4), 0);
                            badge.setContentDescription(getString(R.string.unread_messages_count, unread));
                            GradientDrawable badgeBackground = new GradientDrawable();
                            badgeBackground.setShape(GradientDrawable.OVAL);
                            badgeBackground.setColor(ACCENT);
                            badge.setBackground(badgeBackground);
                            LinearLayout.LayoutParams badgeSize = new LinearLayout.LayoutParams(
                                LinearLayout.LayoutParams.WRAP_CONTENT, dp(28));
                            badgeSize.setMarginStart(dp(8));
                            badge.setMinWidth(dp(28));
                            row.addView(badge, badgeSize);
                        }
                        row.setOnClickListener(v -> selectContact(alias, key));
                        chatsList.addView(row);
                        chatsList.addView(divider());
                    }
                });
            } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException | IllegalStateException error) {
                Log.e("TabulaRemus", "Could not load chat previews", error);
                runOnUiThread(() -> {
                    if (revision != contactsRevision || isFinishing() || isDestroyed()
                            || !filter.equals(search.getText().toString().trim().toLowerCase(Locale.ROOT))) return;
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

    private void enterContactCode() {
        EditText code = field(getString(R.string.contact_code_hint),
            InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        AlertDialog dialog = new AlertDialog.Builder(this)
            .setTitle(R.string.enter_contact_code)
            .setMessage(R.string.contact_code_verify)
            .setView(code)
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(R.string.continue_contact_code, null)
            .create();
        contactDialog = dialog;
        dialog.setOnDismissListener(ignored -> {
            if (contactDialog == dialog) contactDialog = null;
        });
        dialog.setOnShowListener(ignored -> dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
            String key = code.getText().toString().replaceAll("\\s", "").toLowerCase(Locale.ROOT);
            try {
                parseKey(key);
                if (!key.matches("[0-9a-f]{64}")) throw new IOException(getString(R.string.key_hex));
                if (key.equalsIgnoreCase(ownKey)) throw new IOException(getString(R.string.contact_own_key));
                dialog.dismiss();
                editContact(-1, "", key);
            } catch (IOException error) {
                code.setError(error.getMessage());
            }
        }));
        dialog.show();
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
                PinnedContacts.saveContact(contacts, index, name, publicKey);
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
        automaticNetworkInvalidated = false;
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
                automaticNetworkInvalidated = true;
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
        automaticNetworkInvalidated = false;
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
        automaticRetryAt = SystemClock.elapsedRealtime() + CONNECTION_RETRY_MS;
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
            automaticRetryAt = SystemClock.elapsedRealtime() + CONNECTION_RETRY_MS;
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

    private void reconcileAutomaticNetwork() {
        if (!resumed || isFinishing() || isDestroyed() || !automaticRelay
                || contactAlias(peerKey) == null || callId != null || pendingContactCall
                || pendingIncomingCall != null || startingOutgoingCall || pendingServiceCall != null
                || (activeCallService != null && activeCallService.hasCall())) return;
        ConnectivityManager manager = (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
        Network network = manager.getActiveNetwork();
        NetworkCapabilities capabilities = network == null ? null : manager.getNetworkCapabilities(network);
        if (capabilities == null || !capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                || capabilities.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                || (!capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
                    && !capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR))) return;
        if (!automaticNetworkInvalidated && (callNetwork == null || network.equals(callNetwork))) return;
        String peer = peerKey;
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
            CallHistoryEvents.stopped(this, peerKey, signal.id);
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
        try {
            CallHistoryEvents.incoming(this, peerKey, CallSignal.idBytes(signal.id),
                System.currentTimeMillis() + timeout);
        } catch (IOException error) {
            Log.e("TabulaRemus", "Could not identify incoming call", error);
            status.setText(R.string.call_history_save_failed);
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
        if (!BuildConfig.ALLOW_SCREEN_CAPTURE) {
            dialog.getWindow().setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE);
        }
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
        if (oldId != null && !outgoingCall && !callConnected
                && getString(R.string.call_declined).equals(reason)) {
            CallHistoryEvents.updateIncoming(this, peerKey, oldId, false);
        } else if (oldId != null && !outgoingCall && !callConnected
                && (getString(R.string.call_peer_ended).equals(reason)
                    || getString(R.string.call_timeout).equals(reason))) {
            CallHistoryEvents.stopped(this, peerKey, oldId);
        }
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
        LinearLayout content = panel();
        content.addView(image, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(240)));
        TextView code = label(getString(R.string.own_identity_code, ownKey), 13);
        code.setTextIsSelectable(true);
        content.addView(code);
        AlertDialog dialog = new AlertDialog.Builder(this)
            .setTitle(title).setMessage(message).setView(content)
            .setPositiveButton(android.R.string.ok, null).create();
        if (!BuildConfig.ALLOW_SCREEN_CAPTURE) {
            dialog.getWindow().setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE);
        }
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
        if (!BuildConfig.ALLOW_SCREEN_CAPTURE) {
            dialog.getWindow().setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE);
        }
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
            markDisplayedRead(peerKey, generation, page.entries);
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

    private void markDisplayedRead(String peer, long current, List<ConversationStore.Entry> entries) {
        Context context = getApplicationContext();
        historyWorker.execute(() -> {
            try (ConversationStore store = new ConversationStore(context)) {
                store.markDisplayedRead(peer, entries);
            } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException
                    | IllegalStateException error) {
                Log.e("TabulaRemus", "Could not update unread messages", error);
                runOnUiThread(() -> {
                    if (generation == current && !isFinishing() && !isDestroyed()) {
                        historyWarning.setText(R.string.history_save_failed);
                    }
                });
            }
        });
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
        if (networkCallbackRegistered) {
            ((ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE))
                .unregisterNetworkCallback(networkCallback);
            networkCallbackRegistered = false;
        }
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
        main.removeCallbacks(expireCallHistory);
        main.removeCallbacks(expireSocial);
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
        reconcileAutomaticNetwork();
        if (messagesPanel.getVisibility() == View.VISIBLE && contactAlias(peerKey) != null) {
            loadHistory(peerKey, generation, historyBefore, viewingOlderHistory);
        }
        if (appData != null) refreshCallHistory();
        if (appData != null) refreshSocial();
        if (deliveryEnabled() || callsWithoutMessages()) {
            startDelivery();
            requestDefaultDeliveryNotifications();
        }
    }
}
