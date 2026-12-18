package io.github.tritue2011.ralo;

import java.util.Locale;

/**
 * Pure Java validator and normalizer for Ralo server URLs.
 * Intentionally has zero Android SDK dependencies so it can be unit-tested with javac/java.
 */
public final class ServerUrlValidator {

    private ServerUrlValidator() {
    }

    public static String normalize(String raw) {
        if (raw == null) {
            throw new IllegalArgumentException("Vui lòng nhập địa chỉ máy chủ.");
        }
        String trimmed = raw.trim();
        if (trimmed.isEmpty()) {
            throw new IllegalArgumentException("Vui lòng nhập địa chỉ máy chủ.");
        }
        for (int i = 0; i < trimmed.length(); i++) {
            if (Character.isWhitespace(trimmed.charAt(i))) {
                throw new IllegalArgumentException("Địa chỉ máy chủ không được chứa khoảng trắng.");
            }
        }
        if (trimmed.indexOf('#') >= 0) {
            throw new IllegalArgumentException("Địa chỉ máy chủ không được chứa đoạn '#...'.");
        }

        int schemeSep = trimmed.indexOf("://");
        if (schemeSep <= 0) {
            throw new IllegalArgumentException("Địa chỉ máy chủ phải bắt đầu bằng https:// hoặc http://.");
        }

        String scheme = trimmed.substring(0, schemeSep).toLowerCase(Locale.ROOT);
        if (!"https".equals(scheme) && !"http".equals(scheme)) {
            throw new IllegalArgumentException("Chỉ hỗ trợ giao thức https:// hoặc http://.");
        }

        String rest = trimmed.substring(schemeSep + 3);
        if (rest.indexOf('?') >= 0) {
            throw new IllegalArgumentException("Địa chỉ máy chủ không được chứa tham số truy vấn '?...'.");
        }

        int slashIdx = rest.indexOf('/');
        String rawAuthority = slashIdx >= 0 ? rest.substring(0, slashIdx) : rest;
        String rawPath = slashIdx >= 0 ? rest.substring(slashIdx) : "";

        String authority = validateAuthority(rawAuthority, scheme);
        String origin = scheme + "://" + authority;

        if (rawPath.isEmpty() || isOnlySlashes(rawPath)) {
            return origin;
        }
        String cleanedPath = stripTrailingSlashes(rawPath);
        return cleanedPath.isEmpty() ? origin : origin + cleanedPath;
    }

    public static String originOf(String url) {
        if (url == null) {
            return null;
        }
        String trimmed = url.trim();
        int schemeSep = trimmed.indexOf("://");
        if (schemeSep <= 0) {
            return null;
        }
        String scheme = trimmed.substring(0, schemeSep).toLowerCase(Locale.ROOT);
        if (!"https".equals(scheme) && !"http".equals(scheme)) {
            return null;
        }
        String rest = trimmed.substring(schemeSep + 3);
        int end = rest.length();
        for (int i = 0; i < rest.length(); i++) {
            char c = rest.charAt(i);
            if (c == '/' || c == '?' || c == '#') {
                end = i;
                break;
            }
        }
        try {
            String authority = validateAuthority(rest.substring(0, end), scheme);
            return scheme + "://" + authority;
        } catch (IllegalArgumentException ex) {
            return null;
        }
    }

    public static boolean isSameOrigin(String url, String origin) {
        String a = originOf(url);
        String b = originOf(origin);
        return a != null && a.equals(b);
    }

    public static boolean isCleartextHttp(String url) {
        return url != null && url.trim().toLowerCase(Locale.ROOT).startsWith("http://");
    }

    private static String validateAuthority(String authority, String scheme) {
        if (authority == null || authority.isEmpty()) {
            throw new IllegalArgumentException("Thiếu tên miền hoặc địa chỉ IP máy chủ.");
        }
        if (authority.indexOf('@') >= 0) {
            throw new IllegalArgumentException("Không cho phép nhúng tài khoản/mật khẩu trong URL máy chủ.");
        }

        if (authority.startsWith("[")) {
            int closeIdx = authority.indexOf(']');
            if (closeIdx < 0) {
                throw new IllegalArgumentException("Địa chỉ IPv6 thiếu dấu ']'.");
            }
            String ipv6Host = authority.substring(1, closeIdx);
            if (ipv6Host.isEmpty()) {
                throw new IllegalArgumentException("Địa chỉ IPv6 không hợp lệ.");
            }
            String tail = authority.substring(closeIdx + 1);
            String normalizedHost = "[" + ipv6Host.toLowerCase(Locale.ROOT) + "]";
            if (tail.isEmpty()) {
                return normalizedHost;
            }
            if (!tail.startsWith(":")) {
                throw new IllegalArgumentException("Định dạng địa chỉ máy chủ không hợp lệ.");
            }
            String portStr = tail.substring(1);
            int port = validatePort(portStr);
            return isDefaultPort(scheme, port) ? normalizedHost : normalizedHost + ":" + port;
        }

        int colonIdx = authority.indexOf(':');
        if (colonIdx >= 0) {
            String host = authority.substring(0, colonIdx);
            String portStr = authority.substring(colonIdx + 1);
            if (host.isEmpty()) {
                throw new IllegalArgumentException("Thiếu tên miền hoặc địa chỉ IP máy chủ.");
            }
            if (portStr.indexOf(':') >= 0) {
                throw new IllegalArgumentException("Địa chỉ IPv6 cần đặt trong ngoặc vuông [..].");
            }
            int port = validatePort(portStr);
            String normalizedHost = host.toLowerCase(Locale.ROOT);
            return isDefaultPort(scheme, port) ? normalizedHost : normalizedHost + ":" + port;
        }

        return authority.toLowerCase(Locale.ROOT);
    }

    private static boolean isDefaultPort(String scheme, int port) {
        return ("https".equals(scheme) && port == 443)
                || ("http".equals(scheme) && port == 80);
    }

    private static int validatePort(String portStr) {
        if (portStr.isEmpty()) {
            throw new IllegalArgumentException("Cổng máy chủ không được để trống.");
        }
        for (int i = 0; i < portStr.length(); i++) {
            char c = portStr.charAt(i);
            if (c < '0' || c > '9') {
                throw new IllegalArgumentException("Cổng máy chủ không hợp lệ (cần từ 1 đến 65535).");
            }
        }
        final int port;
        try {
            port = Integer.parseInt(portStr);
        } catch (NumberFormatException ex) {
            throw new IllegalArgumentException("Cổng máy chủ không hợp lệ (cần từ 1 đến 65535).");
        }
        if (port < 1 || port > 65535) {
            throw new IllegalArgumentException("Cổng máy chủ phải từ 1 đến 65535.");
        }
        return port;
    }

    private static boolean isOnlySlashes(String path) {
        for (int i = 0; i < path.length(); i++) {
            if (path.charAt(i) != '/') {
                return false;
            }
        }
        return true;
    }

    private static String stripTrailingSlashes(String path) {
        int end = path.length();
        while (end > 0 && path.charAt(end - 1) == '/') {
            end--;
        }
        return path.substring(0, end);
    }
}
