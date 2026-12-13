package eu.shaffe.tomi.ui.common

import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.provider.MediaStore
import eu.shaffe.tomi.core.Attachment
import eu.shaffe.tomi.share.FileDownloads
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.IOException

/**
 * Copies the file behind [uri] (`content://` of the core only) into the shared `Downloads/Tomi` folder with MediaStore: no storage
 * permission is needed on API 29+ (minSdk is 33), and none is declared. Only for a file of a normal item: the callers never get here for
 * a hidden one ([FileDownloads.download] refuses it).
 *
 * The entry is only ever INSERTED, never updated or replaced: when the name is already taken (an earlier download), MediaStore gives
 * the new file a free one (`name (1).ext`), so nothing is overwritten. It stays invisible to other apps (`IS_PENDING`) until the copy is
 * complete and is removed if it fails. Returns false on any failure.
 */
suspend fun saveToDownloads(context: Context, uri: String, attachment: Attachment): Boolean =
    saveToMediaStore(
        context = context,
        uri = uri,
        collection = MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY),
        displayName = FileDownloads.fileName(attachment.name),
        mimeType = FileDownloads.mimeType(attachment.mime),
        relativePath = FileDownloads.RELATIVE_PATH,
    )

/**
 * Copies the file behind [uri] (`content://` only) into a MediaStore [collection] under [relativePath], keeping the entry
 * `IS_PENDING` until the copy completes and removing it on failure or cancellation. Returns false on any failure.
 */
internal suspend fun saveToMediaStore(
    context: Context,
    uri: String,
    collection: Uri,
    displayName: String,
    mimeType: String,
    relativePath: String,
): Boolean = withContext(Dispatchers.IO) {
    val source = Uri.parse(uri)
    if (source.scheme != "content") return@withContext false
    val resolver = context.contentResolver
    val pending = ContentValues().apply {
        put(MediaStore.MediaColumns.DISPLAY_NAME, displayName)
        put(MediaStore.MediaColumns.MIME_TYPE, mimeType)
        put(MediaStore.MediaColumns.RELATIVE_PATH, relativePath)
        put(MediaStore.MediaColumns.IS_PENDING, 1)
    }
    val target = try {
        resolver.insert(collection, pending)
    } catch (_: RuntimeException) {
        null
    } ?: return@withContext false
    try {
        (resolver.openInputStream(source) ?: throw IOException("no stream")).use { input ->
            (resolver.openOutputStream(target) ?: throw IOException("no output")).use { output ->
                input.copyTo(output)
            }
        }
        resolver.update(target, ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }, null, null)
        true
    } catch (e: CancellationException) {
        resolver.delete(target, null, null)
        throw e
    } catch (_: Exception) {
        resolver.delete(target, null, null)
        false
    }
}
