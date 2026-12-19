package io.github.tritue2011.ralo;

import android.Manifest;
import android.annotation.SuppressLint;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.Typeface;
import android.media.AudioAttributes;
import android.media.AudioDeviceCallback;
import android.media.AudioDeviceInfo;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.net.Uri;
import android.net.http.SslError;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.MediaStore;
import android.text.InputType;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.webkit.CookieManager;
import android.webkit.GeolocationPermissions;
import android.webkit.JavascriptInterface;
import android.webkit.MimeTypeMap;
import android.webkit.PermissionRequest;
import android.webkit.SslErrorHandler;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.activity.OnBackPressedCallback;
import androidx.activity.result.ActivityResult;
import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.annotation.NonNull;
import androidx.appcompat.app.AlertDialog;
import androidx.appcompat.app.AppCompatActivity;
import androidx.core.app.ActivityCompat;
import androidx.core.content.ContextCompat;
import androidx.core.content.FileProvider;
import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import java.io.File;
import java.io.IOException;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

public class MainActivity extends AppCompatActivity {

    private static final String PREFS_NAME = "ralo_client_prefs";
    private static final String KEY_SERVER_URL = "server_url";
    private static final String USER_AGENT_SUFFIX = " RaloClient/0.2.52";
    private static final int REQ_MEDIA_PERMISSIONS = 2001;
    private static final int REQ_CAMERA_FOR_CAPTURE = 2002;
    private static final int REQ_BLUETOOTH_CONNECT = 2003;
    private static final int REQ_LOCATION_PERMISSION = 2004;

    private WebView webView;
    private ScrollView setupOverlay;
    private EditText serverUrlInput;
    private TextView setupErrorText;
    private Button setupCancelButton;

    private String savedServerUrl;
    private String savedServerOrigin;
    private AudioManager audioManager;
    private boolean callMediaActive = false;
    private boolean keepAliveStarted = false;
    private boolean callAudioModeActive = false;
    private boolean preferSpeakerRoute = false;
    private boolean bluetoothPermissionRequested = false;
    private AudioDeviceCallback audioDeviceCallback;
    private boolean audioDeviceCallbackRegistered = false;
    private final Set<Integer> knownExternalAudioDeviceIds = new HashSet<>();
    private int previousAudioMode = AudioManager.MODE_NORMAL;
    private AudioFocusRequest audioFocusRequest = null;
    private PermissionRequest pendingPermissionRequest;
    private String pendingGeoOrigin;
    private GeolocationPermissions.Callback pendingGeoCallback;
    private ActivityResultLauncher<Intent> fileChooserLauncher;
    private ValueCallback<Uri[]> filePathCallback;
    private Uri pendingCameraImageUri;
    private File pendingCameraImageFile;
    private String[] pendingCaptureAcceptTypes;
    private boolean pendingCaptureMultiple;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        audioManager = (AudioManager) getSystemService(Context.AUDIO_SERVICE);

        fileChooserLauncher = registerForActivityResult(
                new ActivityResultContracts.StartActivityForResult(),
                this::handleFileChooserResult
        );

        buildUi();
        configureWebView();
        registerBackHandler();

        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        String stored = prefs.getString(KEY_SERVER_URL, null);
        if (stored != null && !stored.trim().isEmpty()) {
            try {
                String normalized = ServerUrlValidator.normalize(stored);
                connectToServer(normalized);
                return;
            } catch (IllegalArgumentException ignored) {
                prefs.edit().remove(KEY_SERVER_URL).apply();
            }
        }
        showSetupOverlay(null, null);
    }

    private void buildUi() {
        FrameLayout root = new FrameLayout(this);
        root.setLayoutParams(new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
        ));
        root.setBackgroundColor(Color.parseColor("#0F172A"));

        LinearLayout mainContainer = new LinearLayout(this);
        mainContainer.setOrientation(LinearLayout.VERTICAL);
        mainContainer.setLayoutParams(new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
        ));


        webView = new WebView(this);
        LinearLayout.LayoutParams webParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1.0f
        );
        webView.setLayoutParams(webParams);

        // 18/12 chủ máy: «không đẹp và tối ưu như Zalo» ⇒ bỏ thanh «Ralo / Đổi máy chủ» chiếm chỗ; đổi máy chủ qua nút Quay lại ở màn đầu.
        mainContainer.addView(webView);

        setupOverlay = new ScrollView(this);
        setupOverlay.setLayoutParams(new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
        ));
        setupOverlay.setBackgroundColor(Color.parseColor("#0F172A"));
        setupOverlay.setFillViewport(true);
        setupOverlay.setClickable(true);

        LinearLayout centerWrapper = new LinearLayout(this);
        centerWrapper.setOrientation(LinearLayout.VERTICAL);
        centerWrapper.setGravity(Gravity.CENTER);
        centerWrapper.setPadding(dp(20), dp(24), dp(20), dp(24));

        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackgroundColor(Color.parseColor("#1E293B"));
        card.setPadding(dp(20), dp(22), dp(20), dp(22));
        LinearLayout.LayoutParams cardParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
        );
        card.setLayoutParams(cardParams);

        TextView setupTitle = new TextView(this);
        setupTitle.setText(R.string.setup_title);
        setupTitle.setTextColor(Color.parseColor("#F8FAFC"));
        setupTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 20);
        setupTitle.setTypeface(Typeface.DEFAULT_BOLD);

        serverUrlInput = new EditText(this);
        serverUrlInput.setHint(R.string.setup_hint);
        serverUrlInput.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        serverUrlInput.setSingleLine(true);
        serverUrlInput.setTextColor(Color.parseColor("#F8FAFC"));
        serverUrlInput.setHintTextColor(Color.parseColor("#64748B"));
        serverUrlInput.setBackgroundColor(Color.parseColor("#0F172A"));
        serverUrlInput.setPadding(dp(12), dp(12), dp(12), dp(12));
        LinearLayout.LayoutParams inputParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
        );
        inputParams.topMargin = dp(16);
        serverUrlInput.setLayoutParams(inputParams);

        setupErrorText = new TextView(this);
        setupErrorText.setTextColor(Color.parseColor("#FECACA"));
        setupErrorText.setBackgroundColor(Color.parseColor("#450A0A"));
        setupErrorText.setPadding(dp(12), dp(10), dp(12), dp(10));
        setupErrorText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        setupErrorText.setVisibility(View.GONE);
        LinearLayout.LayoutParams errParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
        );
        errParams.topMargin = dp(12);
        setupErrorText.setLayoutParams(errParams);

        TextView warningText = new TextView(this);
        warningText.setText(R.string.setup_warning);
        warningText.setTextColor(Color.parseColor("#FDE68A"));
        warningText.setBackgroundColor(Color.parseColor("#451A03"));
        warningText.setPadding(dp(12), dp(10), dp(12), dp(10));
        warningText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        LinearLayout.LayoutParams warnParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
        );
        warnParams.topMargin = dp(12);
        warningText.setLayoutParams(warnParams);

        Button connectBtn = new Button(this);
        connectBtn.setText(R.string.setup_connect);
        connectBtn.setAllCaps(false);
        connectBtn.setTextColor(Color.WHITE);
        connectBtn.setBackgroundColor(Color.parseColor("#0284C7"));
        LinearLayout.LayoutParams btnParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
        );
        btnParams.topMargin = dp(16);
        connectBtn.setLayoutParams(btnParams);
        connectBtn.setOnClickListener(v -> onConnectClicked());

        setupCancelButton = new Button(this);
        setupCancelButton.setText("Quay lại");
        setupCancelButton.setAllCaps(false);
        setupCancelButton.setTextColor(Color.parseColor("#CBD5E1"));
        setupCancelButton.setBackgroundColor(Color.parseColor("#334155"));
        LinearLayout.LayoutParams cancelParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
        );
        cancelParams.topMargin = dp(10);
        setupCancelButton.setLayoutParams(cancelParams);
        setupCancelButton.setVisibility(View.GONE);
        setupCancelButton.setOnClickListener(v -> setupOverlay.setVisibility(View.GONE));

        card.addView(setupTitle);
        card.addView(serverUrlInput);
        card.addView(setupErrorText);
        card.addView(warningText);
        card.addView(connectBtn);
        card.addView(setupCancelButton);
        centerWrapper.addView(card);
        setupOverlay.addView(centerWrapper);

        root.addView(mainContainer);
        root.addView(setupOverlay);
        setContentView(root);

        ViewCompat.setOnApplyWindowInsetsListener(root, (v, windowInsets) -> {
            Insets insets = windowInsets.getInsets(
                    WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout()
            );
            v.setPadding(insets.left, insets.top, insets.right, insets.bottom);
            return WindowInsetsCompat.CONSUMED;
        });
        ViewCompat.requestApplyInsets(root);
    }

    @SuppressLint("SetJavaScriptEnabled")
    private void configureWebView() {
        WebSettings settings = webView.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setMediaPlaybackRequiresUserGesture(false);
        settings.setGeolocationEnabled(true);
        settings.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
        // Cỡ chữ hệ thống lớn làm WebView phóng to cả giao diện (chữ, ảnh đại diện, hàng chat) ⇒ giữ 100% như app Zalo.
        settings.setTextZoom(100);

        String baseUa = settings.getUserAgentString();
        settings.setUserAgentString((baseUa != null ? baseUa : "") + USER_AGENT_SUFFIX);

        CookieManager cookieManager = CookieManager.getInstance();
        cookieManager.setAcceptCookie(true);
        cookieManager.setAcceptThirdPartyCookies(webView, true);

        webView.addJavascriptInterface(new RaloAndroidBridge(), "RaloAndroid");

        webView.setWebChromeClient(new WebChromeClient() {
            @Override
            public Bitmap getDefaultVideoPoster() {
                return Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888);
            }

            @Override
            public void onPermissionRequest(PermissionRequest request) {
                runOnUiThread(() -> handleWebPermissionRequest(request));
            }

            @Override
            public void onPermissionRequestCanceled(PermissionRequest request) {
                runOnUiThread(() -> {
                    if (pendingPermissionRequest == request) {
                        pendingPermissionRequest = null;
                    }
                });
            }

            @Override
            public void onGeolocationPermissionsShowPrompt(
                    String origin,
                    GeolocationPermissions.Callback callback
            ) {
                runOnUiThread(() -> handleGeolocationPermissionPrompt(origin, callback));
            }

            @Override
            public void onGeolocationPermissionsHidePrompt() {
                runOnUiThread(() -> cancelPendingGeoPermission());
            }

            @Override
            public boolean onShowFileChooser(
                    WebView webView,
                    ValueCallback<Uri[]> callback,
                    FileChooserParams fileChooserParams
            ) {
                if (callback == null) {
                    return false;
                }
                cancelFileChooser();
                filePathCallback = callback;

                String[] acceptTypes = fileChooserParams != null
                        ? fileChooserParams.getAcceptTypes()
                        : null;
                boolean allowMultiple = fileChooserParams != null
                        && fileChooserParams.getMode() == FileChooserParams.MODE_OPEN_MULTIPLE;
                boolean captureEnabled = fileChooserParams != null
                        && fileChooserParams.isCaptureEnabled();

                if (captureEnabled
                        && acceptsImages(acceptTypes)
                        && ContextCompat.checkSelfPermission(MainActivity.this, Manifest.permission.CAMERA)
                                != PackageManager.PERMISSION_GRANTED) {
                    pendingCaptureAcceptTypes = acceptTypes;
                    pendingCaptureMultiple = allowMultiple;
                    ActivityCompat.requestPermissions(
                            MainActivity.this,
                            new String[]{Manifest.permission.CAMERA},
                            REQ_CAMERA_FOR_CAPTURE
                    );
                    return true;
                }

                launchFileChooser(acceptTypes, allowMultiple, captureEnabled);
                return true;
            }
        });

        webView.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                Uri uri = request.getUrl();
                if (uri == null) {
                    return true;
                }
                String url = uri.toString();
                if ("about:blank".equalsIgnoreCase(url)) {
                    return false;
                }
                if (savedServerOrigin != null && ServerUrlValidator.isSameOrigin(url, savedServerOrigin)) {
                    return false;
                }
                String scheme = uri.getScheme();
                if (scheme != null) {
                    String lower = scheme.toLowerCase(Locale.ROOT);
                    if ("http".equals(lower) || "https".equals(lower)
                            || "mailto".equals(lower) || "tel".equals(lower)) {
                        openExternalUri(uri);
                    }
                }
                return true;
            }

            @Override
            public void onReceivedSslError(WebView view, SslErrorHandler handler, SslError error) {
                handler.cancel();
                runOnUiThread(() -> showSslErrorDialog(error));
            }
        });
    }

    private void registerBackHandler() {
        getOnBackPressedDispatcher().addCallback(this, new OnBackPressedCallback(true) {
            @Override
            public void handleOnBackPressed() {
                if (setupOverlay.getVisibility() == View.VISIBLE && savedServerUrl != null) {
                    setupOverlay.setVisibility(View.GONE);
                } else if (webView.canGoBack()) {
                    webView.goBack();
                } else {
                    new AlertDialog.Builder(MainActivity.this)
                            .setItems(new CharSequence[]{"Thoát Ralo", getString(R.string.change_server)}, (d, which) -> {
                                if (which == 0) {
                                    setEnabled(false);
                                    getOnBackPressedDispatcher().onBackPressed();
                                    setEnabled(true);
                                } else {
                                    showSetupOverlay(savedServerUrl, null);
                                }
                            })
                            .show();
                }
            }
        });
    }

    private void onConnectClicked() {
        String raw = serverUrlInput.getText() != null ? serverUrlInput.getText().toString() : "";
        try {
            String normalized = ServerUrlValidator.normalize(raw);
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            prefs.edit().putString(KEY_SERVER_URL, normalized).apply();
            connectToServer(normalized);
        } catch (IllegalArgumentException ex) {
            showSetupOverlay(raw, ex.getMessage());
        }
    }

    private void connectToServer(String normalizedUrl) {
        savedServerUrl = normalizedUrl;
        savedServerOrigin = ServerUrlValidator.originOf(normalizedUrl);
        setCallMediaActive(false);
        exitCallAudioMode();
        setupErrorText.setVisibility(View.GONE);
        setupOverlay.setVisibility(View.GONE);
        webView.loadUrl(normalizedUrl);
    }

    private void showSetupOverlay(String prefill, String errorMsg) {
        if (prefill != null) {
            serverUrlInput.setText(prefill);
            serverUrlInput.setSelection(prefill.length());
        }
        if (errorMsg != null && !errorMsg.trim().isEmpty()) {
            setupErrorText.setText(errorMsg);
            setupErrorText.setVisibility(View.VISIBLE);
        } else {
            setupErrorText.setVisibility(View.GONE);
        }
        setupCancelButton.setVisibility(savedServerUrl != null ? View.VISIBLE : View.GONE);
        setupOverlay.setVisibility(View.VISIBLE);
    }

    private void handleWebPermissionRequest(PermissionRequest request) {
        if (request == null) {
            return;
        }
        Uri originUri = request.getOrigin();
        String originStr = originUri != null ? originUri.toString() : null;
        if (savedServerOrigin == null || !ServerUrlValidator.isSameOrigin(originStr, savedServerOrigin)) {
            request.deny();
            return;
        }
        String[] resources = request.getResources();
        if (resources == null || resources.length == 0) {
            request.deny();
            return;
        }

        List<String> neededAndroidPerms = new ArrayList<>();
        boolean wantsAudio = false;
        boolean wantsVideo = false;
        for (String res : resources) {
            if (PermissionRequest.RESOURCE_AUDIO_CAPTURE.equals(res)) {
                wantsAudio = true;
                if (ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO)
                        != PackageManager.PERMISSION_GRANTED) {
                    neededAndroidPerms.add(Manifest.permission.RECORD_AUDIO);
                }
            } else if (PermissionRequest.RESOURCE_VIDEO_CAPTURE.equals(res)) {
                wantsVideo = true;
                if (ContextCompat.checkSelfPermission(this, Manifest.permission.CAMERA)
                        != PackageManager.PERMISSION_GRANTED) {
                    neededAndroidPerms.add(Manifest.permission.CAMERA);
                }
            }
        }

        if (!wantsAudio && !wantsVideo) {
            request.deny();
            return;
        }

        boolean needsBluetoothPerm = wantsAudio
                && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                && ContextCompat.checkSelfPermission(this, Manifest.permission.BLUETOOTH_CONNECT)
                        != PackageManager.PERMISSION_GRANTED
                && !bluetoothPermissionRequested;

        if (neededAndroidPerms.isEmpty()) {
            grantWebResources(request, wantsAudio, wantsVideo);
            if (needsBluetoothPerm) {
                ensureBluetoothConnectPermission();
            }
            return;
        }

        if (needsBluetoothPerm) {
            bluetoothPermissionRequested = true;
            neededAndroidPerms.add(Manifest.permission.BLUETOOTH_CONNECT);
        }

        if (pendingPermissionRequest != null) {
            pendingPermissionRequest.deny();
        }
        pendingPermissionRequest = request;
        ActivityCompat.requestPermissions(
                this,
                neededAndroidPerms.toArray(new String[0]),
                REQ_MEDIA_PERMISSIONS
        );
    }

    private void handleGeolocationPermissionPrompt(
            String origin,
            GeolocationPermissions.Callback callback
    ) {
        if (callback == null) {
            return;
        }
        if (origin == null
                || savedServerOrigin == null
                || !ServerUrlValidator.isSameOrigin(origin, savedServerOrigin)) {
            callback.invoke(origin, false, false);
            return;
        }
        boolean hasFine = ContextCompat.checkSelfPermission(this, Manifest.permission.ACCESS_FINE_LOCATION)
                == PackageManager.PERMISSION_GRANTED;
        boolean hasCoarse = ContextCompat.checkSelfPermission(this, Manifest.permission.ACCESS_COARSE_LOCATION)
                == PackageManager.PERMISSION_GRANTED;
        if (hasFine || hasCoarse) {
            callback.invoke(origin, true, false);
            return;
        }
        cancelPendingGeoPermission();
        pendingGeoOrigin = origin;
        pendingGeoCallback = callback;
        ActivityCompat.requestPermissions(
                this,
                new String[]{
                        Manifest.permission.ACCESS_FINE_LOCATION,
                        Manifest.permission.ACCESS_COARSE_LOCATION
                },
                REQ_LOCATION_PERMISSION
        );
    }

    private void cancelPendingGeoPermission() {
        if (pendingGeoCallback != null) {
            GeolocationPermissions.Callback cb = pendingGeoCallback;
            String origin = pendingGeoOrigin;
            pendingGeoCallback = null;
            pendingGeoOrigin = null;
            cb.invoke(origin, false, false);
        }
    }

    private void grantWebResources(PermissionRequest request, boolean grantAudio, boolean grantVideo) {
        String[] resources = request.getResources();
        if (resources == null) {
            request.deny();
            return;
        }
        List<String> granted = new ArrayList<>();
        for (String res : resources) {
            if (grantAudio && PermissionRequest.RESOURCE_AUDIO_CAPTURE.equals(res)) {
                granted.add(res);
            } else if (grantVideo && PermissionRequest.RESOURCE_VIDEO_CAPTURE.equals(res)) {
                granted.add(res);
            }
        }
        if (granted.isEmpty()) {
            request.deny();
            return;
        }
        request.grant(granted.toArray(new String[0]));
        if (granted.contains(PermissionRequest.RESOURCE_AUDIO_CAPTURE)) {
            setCallMediaActive(true);
        }
    }

    @Override
    public void onRequestPermissionsResult(
            int requestCode,
            @NonNull String[] permissions,
            @NonNull int[] grantResults
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == REQ_CAMERA_FOR_CAPTURE) {
            String[] acceptTypes = pendingCaptureAcceptTypes;
            boolean allowMultiple = pendingCaptureMultiple;
            pendingCaptureAcceptTypes = null;
            pendingCaptureMultiple = false;
            if (filePathCallback != null) {
                launchFileChooser(acceptTypes, allowMultiple, true);
            }
            return;
        }
        if (requestCode == REQ_BLUETOOTH_CONNECT) {
            if (callAudioModeActive) {
                applyAudioRoute(preferSpeakerRoute);
            }
            return;
        }
        if (requestCode == REQ_LOCATION_PERMISSION) {
            GeolocationPermissions.Callback cb = pendingGeoCallback;
            String origin = pendingGeoOrigin;
            pendingGeoCallback = null;
            pendingGeoOrigin = null;
            if (webView != null) {
                webView.onResume();
            }
            if (cb != null) {
                boolean hasFine = ContextCompat.checkSelfPermission(this, Manifest.permission.ACCESS_FINE_LOCATION)
                        == PackageManager.PERMISSION_GRANTED;
                boolean hasCoarse = ContextCompat.checkSelfPermission(this, Manifest.permission.ACCESS_COARSE_LOCATION)
                        == PackageManager.PERMISSION_GRANTED;
                boolean sameOrigin = origin != null
                        && savedServerOrigin != null
                        && ServerUrlValidator.isSameOrigin(origin, savedServerOrigin);
                cb.invoke(origin, sameOrigin && (hasFine || hasCoarse), false);
            }
            return;
        }
        if (requestCode != REQ_MEDIA_PERMISSIONS || pendingPermissionRequest == null) {
            return;
        }
        PermissionRequest req = pendingPermissionRequest;
        pendingPermissionRequest = null;

        boolean hasAudio = ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO)
                == PackageManager.PERMISSION_GRANTED;
        boolean hasVideo = ContextCompat.checkSelfPermission(this, Manifest.permission.CAMERA)
                == PackageManager.PERMISSION_GRANTED;
        if (webView != null) {
            webView.onResume();
        }
        grantWebResources(req, hasAudio, hasVideo);
        if (callAudioModeActive) {
            applyAudioRoute(preferSpeakerRoute);
        }
    }

    private void launchFileChooser(String[] acceptTypes, boolean allowMultiple, boolean captureEnabled) {
        List<String> mimeTypes = extractMimeTypes(acceptTypes);
        String primaryType = resolvePrimaryMimeType(mimeTypes);
        boolean wantsImages = acceptsImages(acceptTypes);

        Intent contentIntent = buildOpenableIntent(
                Intent.ACTION_GET_CONTENT, primaryType, mimeTypes, allowMultiple
        );

        Intent captureIntent = null;
        if (captureEnabled
                && wantsImages
                && ContextCompat.checkSelfPermission(this, Manifest.permission.CAMERA)
                        == PackageManager.PERMISSION_GRANTED) {
            captureIntent = createCameraCaptureIntent();
        }

        String chooserTitle = captureIntent != null
                ? "Chọn ảnh hoặc chụp ảnh"
                : (wantsImages ? "Chọn ảnh" : "Chọn tệp");
        Intent chooserIntent = Intent.createChooser(contentIntent, chooserTitle);
        if (captureIntent != null) {
            chooserIntent.putExtra(Intent.EXTRA_INITIAL_INTENTS, new Intent[]{captureIntent});
        }
        try {
            fileChooserLauncher.launch(chooserIntent);
            return;
        } catch (ActivityNotFoundException ignored) {
            cleanupPendingCameraFile();
        }

        try {
            Intent docIntent = buildOpenableIntent(
                    Intent.ACTION_OPEN_DOCUMENT, primaryType, mimeTypes, allowMultiple
            );
            fileChooserLauncher.launch(docIntent);
            return;
        } catch (ActivityNotFoundException ignored) {
            cleanupPendingCameraFile();
        }

        if (wantsImages) {
            try {
                Intent pickIntent = new Intent(Intent.ACTION_PICK);
                pickIntent.setDataAndType(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, "image/*");
                pickIntent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                if (allowMultiple) {
                    pickIntent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
                }
                fileChooserLauncher.launch(pickIntent);
                return;
            } catch (ActivityNotFoundException ignored) {
                cleanupPendingCameraFile();
            }
        }

        cancelFileChooser();
    }

    private static String resolvePrimaryMimeType(List<String> mimeTypes) {
        if (mimeTypes.isEmpty() || mimeTypes.contains("*/*")) {
            return "*/*";
        }
        if (mimeTypes.size() == 1) {
            return mimeTypes.get(0);
        }
        for (String mime : mimeTypes) {
            if (!mime.startsWith("image/")) {
                return "*/*";
            }
        }
        return "image/*";
    }

    private static Intent buildOpenableIntent(
            String action,
            String primaryType,
            List<String> mimeTypes,
            boolean allowMultiple
    ) {
        Intent intent = new Intent(action);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        if (allowMultiple) {
            intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        }
        intent.setType(primaryType);
        if (mimeTypes.size() > 1 && !mimeTypes.contains("*/*")) {
            intent.putExtra(Intent.EXTRA_MIME_TYPES, mimeTypes.toArray(new String[0]));
        }
        return intent;
    }

    private Intent createCameraCaptureIntent() {
        cleanupPendingCameraFile();
        File cacheDir = new File(getCacheDir(), "qr_captures");
        if (!cacheDir.exists() && !cacheDir.mkdirs()) {
            return null;
        }
        try {
            File photoFile = File.createTempFile("qr_", ".jpg", cacheDir);
            Uri photoUri = FileProvider.getUriForFile(
                    this,
                    getPackageName() + ".fileprovider",
                    photoFile
            );
            Intent captureIntent = new Intent(MediaStore.ACTION_IMAGE_CAPTURE);
            captureIntent.putExtra(MediaStore.EXTRA_OUTPUT, photoUri);
            captureIntent.setClipData(ClipData.newRawUri("", photoUri));
            captureIntent.addFlags(
                    Intent.FLAG_GRANT_WRITE_URI_PERMISSION | Intent.FLAG_GRANT_READ_URI_PERMISSION
            );
            if (captureIntent.resolveActivity(getPackageManager()) == null) {
                deleteQuietly(photoFile);
                return null;
            }
            pendingCameraImageFile = photoFile;
            pendingCameraImageUri = photoUri;
            return captureIntent;
        } catch (IOException | IllegalArgumentException e) {
            cleanupPendingCameraFile();
            return null;
        }
    }

    private void handleFileChooserResult(ActivityResult result) {
        ValueCallback<Uri[]> cb = filePathCallback;
        filePathCallback = null;
        if (cb == null) {
            cleanupPendingCameraFile();
            return;
        }

        Uri cameraUri = pendingCameraImageUri;
        File cameraFile = pendingCameraImageFile;
        pendingCameraImageUri = null;
        pendingCameraImageFile = null;

        if (result.getResultCode() != RESULT_OK) {
            deleteQuietly(cameraFile);
            cb.onReceiveValue(null);
            return;
        }

        Intent data = result.getData();
        Uri[] uris = null;
        if (data != null && data.getClipData() != null && data.getClipData().getItemCount() > 1) {
            uris = extractClipDataUris(data.getClipData());
        }
        if (uris == null || uris.length == 0) {
            uris = WebChromeClient.FileChooserParams.parseResult(result.getResultCode(), data);
        }
        if ((uris == null || uris.length == 0) && data != null && data.getData() != null) {
            uris = new Uri[]{data.getData()};
        }
        if ((uris == null || uris.length == 0) && data != null && data.getClipData() != null) {
            uris = extractClipDataUris(data.getClipData());
        }

        boolean usedCameraUri = false;
        if (uris != null && cameraUri != null) {
            for (Uri u : uris) {
                if (cameraUri.equals(u)) {
                    usedCameraUri = true;
                    break;
                }
            }
        }

        if ((uris == null || uris.length == 0)
                && cameraUri != null
                && cameraFile != null
                && cameraFile.exists()
                && cameraFile.length() > 0) {
            uris = new Uri[]{cameraUri};
            usedCameraUri = true;
        }

        if (!usedCameraUri) {
            deleteQuietly(cameraFile);
        }

        cb.onReceiveValue(uris);
    }

    private static Uri[] extractClipDataUris(ClipData clipData) {
        if (clipData == null) {
            return null;
        }
        List<Uri> list = new ArrayList<>();
        for (int i = 0; i < clipData.getItemCount(); i++) {
            Uri itemUri = clipData.getItemAt(i).getUri();
            if (itemUri != null) {
                list.add(itemUri);
            }
        }
        return list.isEmpty() ? null : list.toArray(new Uri[0]);
    }

    private void cancelFileChooser() {
        pendingCaptureAcceptTypes = null;
        pendingCaptureMultiple = false;
        cleanupPendingCameraFile();
        if (filePathCallback != null) {
            ValueCallback<Uri[]> cb = filePathCallback;
            filePathCallback = null;
            cb.onReceiveValue(null);
        }
    }

    private void cleanupPendingCameraFile() {
        File file = pendingCameraImageFile;
        pendingCameraImageFile = null;
        pendingCameraImageUri = null;
        deleteQuietly(file);
    }

    private static void deleteQuietly(File file) {
        if (file != null && file.exists()) {
            //noinspection ResultOfMethodCallIgnored
            file.delete();
        }
    }

    private static List<String> extractMimeTypes(String[] acceptTypes) {
        Set<String> mimeTypes = new LinkedHashSet<>();
        if (acceptTypes == null) {
            return new ArrayList<>(mimeTypes);
        }
        MimeTypeMap mimeTypeMap = MimeTypeMap.getSingleton();
        for (String raw : acceptTypes) {
            if (raw == null) {
                continue;
            }
            for (String part : raw.split(",")) {
                String token = part.trim().toLowerCase(Locale.ROOT);
                if (token.isEmpty()) {
                    continue;
                }
                if (token.startsWith(".")) {
                    String ext = token.substring(1);
                    String mapped = mimeTypeMap.getMimeTypeFromExtension(ext);
                    if (mapped != null && !mapped.isEmpty()) {
                        mimeTypes.add(mapped);
                    }
                } else if (token.contains("/")) {
                    mimeTypes.add(token);
                }
            }
        }
        return new ArrayList<>(mimeTypes);
    }

    private static boolean acceptsImages(String[] acceptTypes) {
        if (acceptTypes == null) {
            return true;
        }
        boolean hasNonEmpty = false;
        for (String raw : acceptTypes) {
            if (raw == null) {
                continue;
            }
            for (String part : raw.split(",")) {
                String token = part.trim().toLowerCase(Locale.ROOT);
                if (token.isEmpty()) {
                    continue;
                }
                hasNonEmpty = true;
                if ("*/*".equals(token) || token.startsWith("image/")) {
                    return true;
                }
                if (".png".equals(token) || ".jpg".equals(token) || ".jpeg".equals(token)
                        || ".webp".equals(token) || ".gif".equals(token) || ".bmp".equals(token)
                        || ".heic".equals(token) || ".heif".equals(token)) {
                    return true;
                }
            }
        }
        return !hasNonEmpty;
    }

    private void setCallMediaActive(boolean active) {
        if (callMediaActive == active) {
            return;
        }
        callMediaActive = active;
        if (active) {
            keepAliveStarted = CallKeepAliveService.start(this);
        } else if (keepAliveStarted) {
            CallKeepAliveService.stop(this);
            keepAliveStarted = false;
        }
    }

    private boolean isWebViewOnSavedOrigin() {
        return savedServerOrigin != null
                && webView != null
                && ServerUrlValidator.isSameOrigin(webView.getUrl(), savedServerOrigin);
    }

    private void ensureBluetoothConnectPermission() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                && ContextCompat.checkSelfPermission(this, Manifest.permission.BLUETOOTH_CONNECT)
                        != PackageManager.PERMISSION_GRANTED
                && !bluetoothPermissionRequested) {
            bluetoothPermissionRequested = true;
            ActivityCompat.requestPermissions(
                    this,
                    new String[]{Manifest.permission.BLUETOOTH_CONNECT},
                    REQ_BLUETOOTH_CONNECT
            );
        }
    }

    private static boolean isExternalCallAudioDevice(AudioDeviceInfo device) {
        if (device == null) {
            return false;
        }
        int type = device.getType();
        return type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO
                || type == AudioDeviceInfo.TYPE_BLE_HEADSET
                || type == AudioDeviceInfo.TYPE_BLE_SPEAKER
                || type == AudioDeviceInfo.TYPE_WIRED_HEADSET
                || type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES
                || type == AudioDeviceInfo.TYPE_USB_HEADSET
                || type == AudioDeviceInfo.TYPE_USB_DEVICE;
    }

    private void registerCallAudioDeviceCallback() {
        if (audioManager == null || audioDeviceCallbackRegistered) {
            return;
        }
        knownExternalAudioDeviceIds.clear();
        try {
            AudioDeviceInfo[] existing = audioManager.getDevices(AudioManager.GET_DEVICES_OUTPUTS);
            if (existing != null) {
                for (AudioDeviceInfo device : existing) {
                    if (isExternalCallAudioDevice(device)) {
                        knownExternalAudioDeviceIds.add(device.getId());
                    }
                }
            }
        } catch (RuntimeException ignored) {
        }
        if (audioDeviceCallback == null) {
            audioDeviceCallback = new AudioDeviceCallback() {
                @Override
                public void onAudioDevicesAdded(AudioDeviceInfo[] addedDevices) {
                    boolean hasNewExternal = false;
                    if (addedDevices != null) {
                        for (AudioDeviceInfo device : addedDevices) {
                            if (isExternalCallAudioDevice(device)
                                    && knownExternalAudioDeviceIds.add(device.getId())) {
                                hasNewExternal = true;
                            }
                        }
                    }
                    if (callAudioModeActive && hasNewExternal) {
                        preferSpeakerRoute = false;
                        applyAudioRoute(false);
                    }
                }

                @Override
                public void onAudioDevicesRemoved(AudioDeviceInfo[] removedDevices) {
                    boolean hadExternal = false;
                    if (removedDevices != null) {
                        for (AudioDeviceInfo device : removedDevices) {
                            if (isExternalCallAudioDevice(device)) {
                                knownExternalAudioDeviceIds.remove(device.getId());
                                hadExternal = true;
                            }
                        }
                    }
                    if (callAudioModeActive && hadExternal) {
                        applyAudioRoute(preferSpeakerRoute);
                    }
                }
            };
        }
        try {
            audioManager.registerAudioDeviceCallback(
                    audioDeviceCallback,
                    new Handler(Looper.getMainLooper())
            );
            audioDeviceCallbackRegistered = true;
        } catch (RuntimeException ignored) {
        }
    }

    private void unregisterCallAudioDeviceCallback() {
        knownExternalAudioDeviceIds.clear();
        if (audioManager == null || audioDeviceCallback == null || !audioDeviceCallbackRegistered) {
            return;
        }
        try {
            audioManager.unregisterAudioDeviceCallback(audioDeviceCallback);
        } catch (RuntimeException ignored) {
        } finally {
            audioDeviceCallbackRegistered = false;
        }
    }

    private void enterCallAudioMode(boolean preferSpeaker) {
        if (audioManager == null) {
            return;
        }
        preferSpeakerRoute = preferSpeaker;
        try {
            if (audioFocusRequest == null) {
                AudioAttributes attrs = new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                        .build();
                audioFocusRequest = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                        .setAudioAttributes(attrs)
                        .setOnAudioFocusChangeListener(focusChange -> {
                        })
                        .build();
                audioManager.requestAudioFocus(audioFocusRequest);
            }
            if (!callAudioModeActive) {
                previousAudioMode = audioManager.getMode();
                callAudioModeActive = true;
            }
            audioManager.setMode(AudioManager.MODE_IN_COMMUNICATION);
            setVolumeControlStream(AudioManager.STREAM_VOICE_CALL);
        } catch (RuntimeException ignored) {
        }
        ensureBluetoothConnectPermission();
        registerCallAudioDeviceCallback();
        applyAudioRoute(preferSpeakerRoute);
    }

    @SuppressWarnings("deprecation")
    private void applyAudioRoute(boolean preferSpeaker) {
        preferSpeakerRoute = preferSpeaker;
        if (audioManager == null) {
            return;
        }
        boolean routed = false;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            try {
                boolean canCheckBt = ContextCompat.checkSelfPermission(
                        this,
                        Manifest.permission.BLUETOOTH_CONNECT
                ) == PackageManager.PERMISSION_GRANTED;
                List<AudioDeviceInfo> devices = audioManager.getAvailableCommunicationDevices();
                AudioDeviceInfo bluetoothDevice = null;
                AudioDeviceInfo wiredDevice = null;
                AudioDeviceInfo speakerDevice = null;
                AudioDeviceInfo earpieceDevice = null;
                for (AudioDeviceInfo device : devices) {
                    int type = device.getType();
                    if (canCheckBt && (type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO
                            || type == AudioDeviceInfo.TYPE_BLE_HEADSET
                            || type == AudioDeviceInfo.TYPE_BLE_SPEAKER)) {
                        if (bluetoothDevice == null) {
                            bluetoothDevice = device;
                        }
                    } else if (type == AudioDeviceInfo.TYPE_WIRED_HEADSET
                            || type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES
                            || type == AudioDeviceInfo.TYPE_USB_HEADSET
                            || type == AudioDeviceInfo.TYPE_USB_DEVICE) {
                        if (wiredDevice == null) {
                            wiredDevice = device;
                        }
                    } else if (type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER) {
                        if (speakerDevice == null) {
                            speakerDevice = device;
                        }
                    } else if (type == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE) {
                        if (earpieceDevice == null) {
                            earpieceDevice = device;
                        }
                    }
                }
                AudioDeviceInfo chosen;
                if (preferSpeaker) {
                    chosen = speakerDevice;
                } else if (bluetoothDevice != null) {
                    chosen = bluetoothDevice;
                } else if (wiredDevice != null) {
                    chosen = wiredDevice;
                } else if (earpieceDevice != null) {
                    chosen = earpieceDevice;
                } else {
                    chosen = speakerDevice;
                }
                if (chosen != null) {
                    routed = audioManager.setCommunicationDevice(chosen);
                }
            } catch (RuntimeException ignored) {
                routed = false;
            }
        }
        if (!routed) {
            try {
                audioManager.setSpeakerphoneOn(preferSpeaker);
            } catch (RuntimeException ignored) {
            }
        }
    }

    @SuppressWarnings("deprecation")
    private void exitCallAudioMode() {
        unregisterCallAudioDeviceCallback();
        preferSpeakerRoute = false;
        if (audioManager == null) {
            callAudioModeActive = false;
            audioFocusRequest = null;
            return;
        }
        if (callAudioModeActive) {
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    audioManager.clearCommunicationDevice();
                } else {
                    audioManager.setSpeakerphoneOn(false);
                }
            } catch (RuntimeException ignored) {
            }
            try {
                audioManager.setMode(previousAudioMode);
            } catch (RuntimeException ignored) {
            }
            try {
                setVolumeControlStream(AudioManager.USE_DEFAULT_STREAM_TYPE);
            } catch (RuntimeException ignored) {
            }
        }
        if (audioFocusRequest != null) {
            try {
                audioManager.abandonAudioFocusRequest(audioFocusRequest);
            } catch (RuntimeException ignored) {
            }
        }
        audioFocusRequest = null;
        callAudioModeActive = false;
    }

    @SuppressWarnings("deprecation")
    private String getCurrentAudioRoute() {
        if (audioManager == null) {
            return "earpiece";
        }
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                AudioDeviceInfo current = audioManager.getCommunicationDevice();
                if (current != null) {
                    int type = current.getType();
                    if (type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO
                            || type == AudioDeviceInfo.TYPE_BLE_HEADSET
                            || type == AudioDeviceInfo.TYPE_BLE_SPEAKER) {
                        return "bluetooth";
                    }
                    if (type == AudioDeviceInfo.TYPE_WIRED_HEADSET
                            || type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES
                            || type == AudioDeviceInfo.TYPE_USB_HEADSET
                            || type == AudioDeviceInfo.TYPE_USB_DEVICE) {
                        return "wired";
                    }
                    if (type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER) {
                        return "speaker";
                    }
                    if (type == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE) {
                        return "earpiece";
                    }
                }
            }
            if (audioManager.isBluetoothScoOn()) {
                return "bluetooth";
            }
            if (audioManager.isWiredHeadsetOn()) {
                return "wired";
            }
            if (audioManager.isSpeakerphoneOn()) {
                return "speaker";
            }
        } catch (RuntimeException ignored) {
        }
        return "earpiece";
    }

    private final class RaloAndroidBridge {
        @JavascriptInterface
        public void setCallActive(boolean active, boolean preferSpeaker) {
            runOnUiThread(() -> {
                if (!isWebViewOnSavedOrigin()) {
                    return;
                }
                setCallMediaActive(active);
                if (active) {
                    enterCallAudioMode(preferSpeaker);
                } else {
                    exitCallAudioMode();
                }
            });
        }

        @JavascriptInterface
        public void setSpeakerphone(boolean on) {
            runOnUiThread(() -> {
                if (!isWebViewOnSavedOrigin()) {
                    return;
                }
                applyAudioRoute(on);
            });
        }

        @JavascriptInterface
        public String getAudioRoute() {
            if (Looper.myLooper() == Looper.getMainLooper()) {
                return isWebViewOnSavedOrigin() ? getCurrentAudioRoute() : "earpiece";
            }
            AtomicReference<String> result = new AtomicReference<>("earpiece");
            CountDownLatch latch = new CountDownLatch(1);
            runOnUiThread(() -> {
                try {
                    if (isWebViewOnSavedOrigin()) {
                        result.set(getCurrentAudioRoute());
                    }
                } finally {
                    latch.countDown();
                }
            });
            try {
                latch.await(250, TimeUnit.MILLISECONDS);
            } catch (InterruptedException ignored) {
                Thread.currentThread().interrupt();
            }
            return result.get();
        }
    }

    private void openExternalUri(Uri uri) {
        try {
            Intent intent = new Intent(Intent.ACTION_VIEW, uri);
            startActivity(intent);
        } catch (ActivityNotFoundException ignored) {
        }
    }

    private void showSslErrorDialog(SslError error) {
        if (isFinishing() || isDestroyed()) {
            return;
        }
        String url = error != null ? error.getUrl() : "";
        new AlertDialog.Builder(this)
                .setTitle("Chứng chỉ SSL/TLS không hợp lệ")
                .setMessage("Không thể xác thực chứng chỉ bảo mật cho " + url
                        + ". Vì lý do an toàn, ứng dụng không tự động bỏ qua lỗi SSL.\n\n"
                        + "Hãy cài chứng chỉ CA tin cậy trong Cài đặt Android, dùng chứng chỉ hợp lệ (ví dụ Let's Encrypt), hoặc đổi sang địa chỉ máy chủ khác.")
                .setPositiveButton("Đổi máy chủ", (d, w) -> showSetupOverlay(savedServerUrl, null))
                .setNegativeButton("Đóng", null)
                .show();
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (webView != null) {
            webView.onResume();
        }
    }

    @Override
    protected void onPause() {
        CookieManager.getInstance().flush();
        if (webView != null && !callMediaActive && pendingPermissionRequest == null && pendingGeoCallback == null && filePathCallback == null) {
            webView.onPause();
        }
        super.onPause();
    }

    @Override
    protected void onStop() {
        CookieManager.getInstance().flush();
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        if (pendingPermissionRequest != null) {
            pendingPermissionRequest.deny();
            pendingPermissionRequest = null;
        }
        cancelPendingGeoPermission();
        cancelFileChooser();
        setCallMediaActive(false);
        exitCallAudioMode();
        if (webView != null) {
            if (webView.getParent() instanceof ViewGroup) {
                ((ViewGroup) webView.getParent()).removeView(webView);
            }
            webView.destroy();
            webView = null;
        }
        super.onDestroy();
    }

    private int dp(int value) {
        return Math.round(TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP,
                value,
                getResources().getDisplayMetrics()
        ));
    }
}
