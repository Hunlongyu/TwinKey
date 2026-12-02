package io.github.hunlongyu.twinkey;

import android.app.Activity;
import android.app.Application;
import android.content.*;
import android.database.Cursor;
import android.net.Uri;
import android.os.*;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.view.WindowManager;
import java.io.*;
import java.security.KeyStore;
import java.security.GeneralSecurityException;
import java.util.Arrays;
import java.util.UUID;
import javax.crypto.*;
import javax.crypto.spec.GCMParameterSpec;

/** Private process initializer and the Android services used by the Rust UI. */
public final class VaultPlatform extends ContentProvider {
    private static final String ALIAS = "twinkey.device.v1";
    private static Context app;

    @Override public boolean onCreate() {
        app = getContext().getApplicationContext();
        ((Application) app).registerActivityLifecycleCallbacks(new Application.ActivityLifecycleCallbacks() {
            public void onActivityCreated(Activity activity, Bundle state) {
                activity.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
            }
            public void onActivityStarted(Activity a) {}
            public void onActivityResumed(Activity a) {}
            public void onActivityPaused(Activity a) {}
            public void onActivityStopped(Activity a) {}
            public void onActivitySaveInstanceState(Activity a, Bundle b) {}
            public void onActivityDestroyed(Activity a) {}
        });
        return true;
    }
    @Override public Cursor query(Uri uri, String[] cols, String where, String[] args, String order) { return null; }
    @Override public String getType(Uri uri) { return null; }
    @Override public Uri insert(Uri uri, ContentValues values) { throw new UnsupportedOperationException(); }
    @Override public int delete(Uri uri, String where, String[] args) { throw new UnsupportedOperationException(); }
    @Override public int update(Uri uri, ContentValues values, String where, String[] args) { throw new UnsupportedOperationException(); }

    public static String vaultPath() {
        return new File(app.getNoBackupFilesDir(), "vault.android").getAbsolutePath();
    }

    public static synchronized byte[] deviceKey(byte[] input, boolean wrap) throws Exception {
        KeyStore store = KeyStore.getInstance("AndroidKeyStore");
        store.load(null);
        SecretKey key = (SecretKey) store.getKey(ALIAS, null);
        if (key == null && wrap) {
            KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
            generator.init(new KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256).build());
            key = generator.generateKey();
        }
        if (key == null) throw new GeneralSecurityException("Missing device key");
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        if (wrap) {
            try {
                cipher.init(Cipher.ENCRYPT_MODE, key);
                byte[] iv = cipher.getIV();
                if (input.length != 32 || iv.length != 12) throw new GeneralSecurityException("Invalid key size");
                byte[] output = Arrays.copyOf(iv, 60);
                cipher.doFinal(input, 0, input.length, output, 12);
                return output;
            } finally {
                Arrays.fill(input, (byte) 0);
            }
        }
        if (input.length != 60) throw new GeneralSecurityException("Invalid wrapped key");
        cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(128, input, 0, 12));
        return cipher.doFinal(input, 12, 48);
    }

    public static byte[] readDocument(String location, int max) throws IOException {
        Uri uri = Uri.parse(location);
        if (!"content".equals(uri.getScheme())) throw new IOException("Unsupported document URI");
        try (InputStream in = app.getContentResolver().openInputStream(uri);
             ByteArrayOutputStream out = new ByteArrayOutputStream()) {
            if (in == null) throw new IOException("Cannot open document");
            byte[] buffer = new byte[8192];
            for (int n; (n = in.read(buffer)) != -1;) {
                if (out.size() + n > max) throw new IOException("Document too large");
                out.write(buffer, 0, n);
            }
            return out.toByteArray();
        }
    }

    public static void writeDocument(String location, byte[] encrypted) throws IOException {
        Uri uri = Uri.parse(location);
        if (!"content".equals(uri.getScheme())) throw new IOException("Unsupported document URI");
        try (OutputStream out = app.getContentResolver().openOutputStream(uri, "wt")) {
            if (out == null) throw new IOException("Cannot save document");
            out.write(encrypted);
        }
    }

    public static void copyCode(String code, int seconds) {
        ClipboardManager clipboard = app.getSystemService(ClipboardManager.class);
        String label = "TwinKey-" + UUID.randomUUID();
        ClipData clip = ClipData.newPlainText(label, code);
        PersistableBundle extras = new PersistableBundle();
        extras.putBoolean("android.content.extra.IS_SENSITIVE", true);
        clip.getDescription().setExtras(extras);
        clipboard.setPrimaryClip(clip);
        new Handler(Looper.getMainLooper()).postDelayed(() -> {
            try {
                ClipDescription description = clipboard.getPrimaryClipDescription();
                if (description != null && label.equals(description.getLabel())) {
                    if (Build.VERSION.SDK_INT >= 28) clipboard.clearPrimaryClip();
                    else clipboard.setPrimaryClip(ClipData.newPlainText("", ""));
                }
            } catch (SecurityException ignored) { /* Background clipboard access is restricted. */ }
        }, seconds * 1000L);
    }
}
