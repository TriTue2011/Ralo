package io.github.tritue2011.ralo;

import android.Manifest;
import android.annotation.SuppressLint;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.graphics.Typeface;
import android.net.Uri;
import android.net.http.SslError;
import android.os.Bundle;
import android.text.InputType;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.webkit.CookieManager;
import android.webkit.PermissionRequest;
import android.webkit.SslErrorHandler;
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
import androidx.annotation.NonNull;
import androidx.appcompat.app.AlertDialog;
import androidx.appcompat.app.AppCompatActivity;
import androidx.core.app.ActivityCompat;
import androidx.core.content.ContextCompat;
import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

public class MainActivity extends AppCompatActivity {

    private static final String PREFS_NAME = "ralo_client_prefs";
    private static final String KEY_SERVER_URL = "server_url";
    private static final String USER_AGENT_SUFFIX = " RaloClient/0.2.52";
    private static final int REQ_MEDIA_PERMISSIONS = 2001;

    private WebView webView;
    private ScrollView setupOverlay;
    private EditText serverUrlInput;
    private TextView setupErrorText;
    private Button setupCancelButton;

    private String savedServerUrl;
    private String savedServerOrigin;
    private boolean callMediaActive = false;
    private boolean keepAliveStarted = false;
    private PermissionRequest pendingPermissionRequest;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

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

        LinearLayout topBar = new LinearLayout(this);
        topBar.setOrientation(LinearLayout.HORIZONTAL);
        topBar.setGravity(Gravity.CENTER_VERTICAL);
        topBar.setBackgroundColor(Color.parseColor("#0F172A"));
        int padH = dp(12);
        int padV = dp(6);
        topBar.setPadding(padH, padV, padH, padV);

        TextView titleView = new TextView(this);
        titleView.setText(R.string.app_name);
        titleView.setTextColor(Color.parseColor("#F8FAFC"));
        titleView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
        titleView.setTypeface(Typeface.DEFAULT_BOLD);
        LinearLayout.LayoutParams titleParams = new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1.0f
        );
        titleView.setLayoutParams(titleParams);

        Button changeServerBtn = new Button(this);
        changeServerBtn.setText(R.string.change_server);
        changeServerBtn.setAllCaps(false);
        changeServerBtn.setTextColor(Color.parseColor("#E2E8F0"));
        changeServerBtn.setBackgroundColor(Color.parseColor("#1E293B"));
        changeServerBtn.setPadding(dp(12), dp(6), dp(12), dp(6));
        changeServerBtn.setOnClickListener(v -> showSetupOverlay(savedServerUrl, null));

        topBar.addView(titleView);
        topBar.addView(changeServerBtn);

        webView = new WebView(this);
        LinearLayout.LayoutParams webParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1.0f
        );
        webView.setLayoutParams(webParams);

        mainContainer.addView(topBar);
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
        settings.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);

        String baseUa = settings.getUserAgentString();
        settings.setUserAgentString((baseUa != null ? baseUa : "") + USER_AGENT_SUFFIX);

        CookieManager cookieManager = CookieManager.getInstance();
        cookieManager.setAcceptCookie(true);
        cookieManager.setAcceptThirdPartyCookies(webView, true);

        webView.setWebChromeClient(new WebChromeClient() {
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
                    setEnabled(false);
                    getOnBackPressedDispatcher().onBackPressed();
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
        Uri originUri = request.getOrigin();
        String originStr = originUri != null ? originUri.toString() : null;
        if (savedServerOrigin == null || !ServerUrlValidator.isSameOrigin(originStr, savedServerOrigin)) {
            request.deny();
            return;
        }

        List<String> neededAndroidPerms = new ArrayList<>();
        boolean wantsAudio = false;
        boolean wantsVideo = false;
        for (String res : request.getResources()) {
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

        if (neededAndroidPerms.isEmpty()) {
            grantWebResources(request, wantsAudio, wantsVideo);
            return;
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

    private void grantWebResources(PermissionRequest request, boolean grantAudio, boolean grantVideo) {
        List<String> granted = new ArrayList<>();
        for (String res : request.getResources()) {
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
        setCallMediaActive(true);
    }

    @Override
    public void onRequestPermissionsResult(
            int requestCode,
            @NonNull String[] permissions,
            @NonNull int[] grantResults
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode != REQ_MEDIA_PERMISSIONS || pendingPermissionRequest == null) {
            return;
        }
        PermissionRequest req = pendingPermissionRequest;
        pendingPermissionRequest = null;

        boolean hasAudio = ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO)
                == PackageManager.PERMISSION_GRANTED;
        boolean hasVideo = ContextCompat.checkSelfPermission(this, Manifest.permission.CAMERA)
                == PackageManager.PERMISSION_GRANTED;
        grantWebResources(req, hasAudio, hasVideo);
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
        if (webView != null && !callMediaActive) {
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
        setCallMediaActive(false);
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
