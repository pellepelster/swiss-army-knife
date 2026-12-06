package io.pelle.sak.notes

import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import androidx.activity.viewModels
import androidx.compose.runtime.Composable
import androidx.core.content.IntentCompat
import androidx.lifecycle.viewModelScope
import io.pelle.sak.core.SakActivity
import io.pelle.sak.core.ui.PhotoScaling
import io.pelle.sak.notes.ui.NotesApp
import kotlinx.coroutines.async

// core takes the login links; the activity takes the photos another app shares, they become a new note
class MainActivity : SakActivity() {
    private val viewModel: NotesViewModel by viewModels()

    override val signinScheme = "io.pelle.sak.notes"

    override val sakViewModel get() = viewModel

    override val appName = R.string.notes_app_name

    @Composable
    override fun Content() = NotesApp(viewModel.model)

    // read at once: a shared photo is readable only while the activity that got it lives. Scaled one
    // after the other (each decoded is many MB), only the ones a note takes, in the scope of the view
    // model, which a rotation keeps; the model says so for the ones left out
    override fun receive(intent: Intent): Boolean {
        val streams =
            if (intent.action == Intent.ACTION_SEND_MULTIPLE) {
                IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
            } else {
                listOfNotNull(IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java))
            }
        val foreign = streams.filter { readable(it.scheme, it.authority, ownAuthorities) }
        val shared = shared(intent.action, intent.type, foreign, intent.getCharSequenceExtra(Intent.EXTRA_TEXT)) ?: return false
        val attached = shared.photos.take(MAX_PHOTOS)
        val scaled = viewModel.viewModelScope.async { attached.map { uri -> PhotoScaling.read(applicationContext, uri) } }
        val reads: List<suspend () -> ByteArray?> =
            attached.indices.map { index -> suspend { scaled.await()[index] } } +
                List(shared.photos.size - attached.size) { suspend { null } }
        viewModel.model.createWithPhotos(reads, shared.text)
        return true
    }

    // the authorities of every provider of this app, its own and the ones merged from core and the
    // libraries (e.g. <package>.photos, <package>.androidx-startup); one entry may name several, split by ;
    private val ownAuthorities: Set<String> by lazy {
        val flags = PackageManager.GET_PROVIDERS or PackageManager.MATCH_DISABLED_COMPONENTS
        val info =
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                packageManager.getPackageInfo(packageName, PackageManager.PackageInfoFlags.of(flags.toLong()))
            } else {
                @Suppress("DEPRECATION")
                packageManager.getPackageInfo(packageName, flags)
            }
        val declared = info.providers.orEmpty().flatMap { it.authority.orEmpty().split(';') }
        // the FileProvider of core, also when the package manager does not name it
        (declared + "$packageName.photos").filter { it.isNotBlank() }.toSet()
    }
}
