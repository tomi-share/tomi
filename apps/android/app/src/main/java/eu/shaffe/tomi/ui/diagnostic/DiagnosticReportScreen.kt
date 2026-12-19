package eu.shaffe.tomi.ui.diagnostic

import android.content.ActivityNotFoundException
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.TomiCore
import eu.shaffe.tomi.core.safeCoreOrNull
import eu.shaffe.tomi.share.ShareActivity
import eu.shaffe.tomi.ui.common.screenContentPadding
import eu.shaffe.tomi.ui.common.tomiContentInsets
import eu.shaffe.tomi.ui.theme.TomiFonts
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/** What the diagnostic report screen shows. */
sealed interface DiagnosticState {
    data object Loading : DiagnosticState

    /** [text] holds no content, title, file or device name, key or identifier (the core builds it from counts, sizes and fixed codes). */
    data class Ready(val text: String) : DiagnosticState

    data object Failed : DiagnosticState
}

/** Builds the report once, when the screen opens. Nothing of it is kept anywhere but here. */
class DiagnosticReportViewModel(private val core: TomiCore) : ViewModel() {
    private val mutableState = MutableStateFlow<DiagnosticState>(DiagnosticState.Loading)
    val state: StateFlow<DiagnosticState> = mutableState.asStateFlow()

    init {
        viewModelScope.launch {
            mutableState.value = safeCoreOrNull { core.diagnosticReport() }?.takeIf { it.isNotBlank() }
                ?.let { DiagnosticState.Ready(it) } ?: DiagnosticState.Failed
        }
    }
}

/**
 * "Diagnostic report": what the core says about this device, in clear, with Copy and Share (the system share sheet). It is safe to hand
 * over: no content, title, file or device name, key or identifier, and the screen says so.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DiagnosticReportScreen(viewModel: DiagnosticReportViewModel, onCopy: (String) -> Unit, onBack: () -> Unit) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val context = LocalContext.current
    var copied by remember { mutableStateOf(false) }
    val title = stringResource(R.string.diagnostic_title)
    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.background),
                title = { Text(title) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Outlined.ArrowBack, contentDescription = stringResource(R.string.action_back))
                    }
                },
            )
        },
        contentWindowInsets = tomiContentInsets,
    ) { padding ->
        Column(
            Modifier.screenContentPadding(padding).fillMaxSize().padding(horizontal = 16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(
                stringResource(R.string.diagnostic_intro),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            when (val s = state) {
                DiagnosticState.Loading -> LinearProgressIndicator(Modifier.fillMaxWidth())
                DiagnosticState.Failed -> Text(
                    stringResource(R.string.diagnostic_failed),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.error,
                )
                is DiagnosticState.Ready -> {
                    Surface(
                        shape = MaterialTheme.shapes.medium,
                        color = MaterialTheme.colorScheme.surfaceContainer,
                        modifier = Modifier.weight(1f).fillMaxWidth(),
                    ) {
                        Text(
                            s.text,
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = TomiFonts.mono),
                            modifier = Modifier.verticalScroll(rememberScrollState()).padding(12.dp),
                        )
                    }
                    if (copied) Text(stringResource(R.string.diagnostic_copied), style = MaterialTheme.typography.labelLarge)
                    Row(Modifier.fillMaxWidth().padding(bottom = 16.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        OutlinedButton(
                            onClick = {
                                onCopy(s.text)
                                copied = true
                            },
                            modifier = Modifier.weight(1f),
                        ) {
                            Icon(Icons.Outlined.ContentCopy, contentDescription = null, modifier = Modifier.padding(end = 8.dp))
                            Text(stringResource(R.string.action_copy))
                        }
                        Button(onClick = { shareText(context, s.text, title) }, modifier = Modifier.weight(1f)) {
                            Icon(Icons.Outlined.Share, contentDescription = null, modifier = Modifier.padding(end = 8.dp))
                            Text(stringResource(R.string.action_share))
                        }
                    }
                }
            }
        }
    }
}

/** The system share sheet with [text] (Tomi's own share target left out). False when no app can receive it. */
private fun shareText(context: Context, text: String, chooserTitle: String): Boolean {
    val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text)
    val chooser = Intent.createChooser(send, chooserTitle)
        .putExtra(Intent.EXTRA_EXCLUDE_COMPONENTS, arrayOf(ComponentName(context, ShareActivity::class.java)))
    return try {
        context.startActivity(chooser)
        true
    } catch (_: ActivityNotFoundException) {
        false
    }
}
