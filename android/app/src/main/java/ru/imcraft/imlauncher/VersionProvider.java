package ru.imcraft.imlauncher;

import android.content.*;
import android.content.pm.ProviderInfo;
import android.database.*;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import java.io.*;

/** Only a completed, user-confirmed APK can be shared with the Android installer. */
public final class VersionProvider extends ContentProvider {
    static final String AUTHORITY="ru.imcraft.imlauncher.versions";
    static final String MIME="application/vnd.android.package-archive";
    static File folder(Context c) { return new File(c.getNoBackupFilesDir(),"versions"); }
    static File updates(Context c) { return new File(c.getNoBackupFilesDir(),"launcher-updates"); }
    static Uri updateUri(String hash) {
        return new Uri.Builder().scheme("content").authority(AUTHORITY).appendPath("update").appendPath(hash+".apk").build();
    }
    static Uri uri(VersionIndex entry) {
        return new Uri.Builder().scheme("content").authority(AUTHORITY).appendPath(entry.key()).build();
    }
    @Override public void attachInfo(Context context, ProviderInfo info) {
        if (info.exported || !info.grantUriPermissions || !AUTHORITY.equals(info.authority))
            throw new SecurityException("VersionProvider must be private.");
        super.attachInfo(context,info);
    }
    @Override public boolean onCreate() { return true; }
    private File resolve(Uri uri) {
        String key=uri.getLastPathSegment();
        if (key!=null && key.matches("[0-9a-f]{64}\\.apk") && uri.equals(updateUri(key.substring(0,64))))
            return new File(updates(getContext()),key);
        if (!"content".equals(uri.getScheme()) || !AUTHORITY.equals(uri.getAuthority()) ||
            !VersionIndex.validFile(key) || !("/"+key).equals(uri.getEncodedPath()) ||
            uri.getEncodedQuery()!=null || uri.getFragment()!=null) throw new IllegalArgumentException("Invalid APK");
        return new File(folder(getContext()),key);
    }
    @Override public String getType(Uri uri) { resolve(uri);return MIME; }
    @Override public Cursor query(Uri uri,String[] projection,String selection,String[] args,String sort) {
        File f=resolve(uri);
        String[] cols=projection!=null?projection:new String[]{OpenableColumns.DISPLAY_NAME,OpenableColumns.SIZE};
        MatrixCursor out=new MatrixCursor(cols,1);
        if (!f.isFile()) return out;
        MatrixCursor.RowBuilder row=out.newRow();
        for(String col:cols) {
            if(OpenableColumns.SIZE.equals(col)) row.add(f.length());
            else if(OpenableColumns.DISPLAY_NAME.equals(col)) row.add(f.getName());
            else row.add(null);
        }
        return out;
    }
    @Override public ParcelFileDescriptor openFile(Uri uri,String mode) throws FileNotFoundException {
        if(!"r".equals(mode))throw new FileNotFoundException("Read only");
        return ParcelFileDescriptor.open(resolve(uri),ParcelFileDescriptor.MODE_READ_ONLY);
    }
    @Override public Uri insert(Uri u,ContentValues v){ throw new UnsupportedOperationException(); }
    @Override public int delete(Uri u,String s,String[] a){ throw new UnsupportedOperationException(); }
    @Override public int update(Uri u,ContentValues v,String s,String[] a){ throw new UnsupportedOperationException(); }
}
