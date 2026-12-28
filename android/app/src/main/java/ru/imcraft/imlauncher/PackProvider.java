package ru.imcraft.imlauncher;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.content.pm.ProviderInfo;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;

/** Read-only, single-document grants. No directory listing, writes, or arbitrary paths. */
public final class PackProvider extends ContentProvider {
    static final String AUTHORITY = "ru.imcraft.imlauncher.packs";

    @Override public void attachInfo(Context context, ProviderInfo info) {
        if (info.exported || !info.grantUriPermissions || !AUTHORITY.equals(info.authority)) {
            throw new SecurityException("PackProvider must be private and use individual URI grants.");
        }
        super.attachInfo(context, info);
    }

    @Override public boolean onCreate() { return true; }

    private File resolve(Uri uri) {
        String key = uri.getLastPathSegment();
        if (!"content".equals(uri.getScheme()) || !AUTHORITY.equals(uri.getAuthority()) ||
                !PackArchive.validKey(key) || !("/" + key).equals(uri.getEncodedPath()) ||
                uri.getQuery() != null || uri.getFragment() != null) {
            throw new IllegalArgumentException("Invalid pack URI.");
        }
        return ContentStore.file(getContext(), key);
    }

    @Override public String getType(Uri uri) {
        resolve(uri);
        return "application/octet-stream";
    }

    @Override public Cursor query(Uri uri, String[] projection, String selection, String[] args, String order) {
        String[] columns = projection != null ? projection :
                new String[]{OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE};
        MatrixCursor cursor = new MatrixCursor(columns, 1);
        try {
            ContentStore.Item item = ContentStore.readInfo(resolve(uri));
            MatrixCursor.RowBuilder row = cursor.newRow();
            for (String column : columns) {
                if (OpenableColumns.DISPLAY_NAME.equals(column)) row.add(item.originalName);
                else if (OpenableColumns.SIZE.equals(column)) row.add(item.size);
                else row.add(null);
            }
        } catch (IOException ignored) {
            // Missing or incomplete files are not visible to clients.
        }
        return cursor;
    }

    @Override public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        if (!"r".equals(mode)) throw new FileNotFoundException("Read-only.");
        File pack = resolve(uri);
        try {
            ContentStore.readInfo(pack);
        } catch (IOException error) {
            throw new FileNotFoundException("Pack unavailable.");
        }
        return ParcelFileDescriptor.open(pack, ParcelFileDescriptor.MODE_READ_ONLY);
    }

    @Override public Uri insert(Uri uri, ContentValues values) { throw new UnsupportedOperationException(); }
    @Override public int update(Uri uri, ContentValues values, String where, String[] args) {
        throw new UnsupportedOperationException();
    }
    @Override public int delete(Uri uri, String where, String[] args) { throw new UnsupportedOperationException(); }
}
