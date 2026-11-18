<script setup lang="ts">
import { ref } from 'vue'
import { api } from '../../lib/api'
import { errorMessage, notify } from '../../lib/notices'
import { fields, tasks } from '../../stores'
import type { ImportSummary } from '../../types'

const summary = ref<ImportSummary | null>(null)
const busy = ref(false)

async function upload(ev: Event) {
  const input = ev.target as HTMLInputElement
  const file = input.files?.[0]
  if (!file) return
  busy.value = true
  try {
    summary.value = await api.importZip(file)
    await Promise.all([tasks.refresh(), fields.load()])
  } catch (e) {
    notify(errorMessage(e), 'error')
  } finally {
    busy.value = false
    input.value = ''
  }
}
</script>

<template>
  <div class="settings-block">
    <h3>Import and export</h3>
    <p class="muted">
      Import a zip of task files and <code>fields.yaml</code>, such as the old GTD app's data folder zipped up, or an export
      from here. Tasks you already have are skipped, so importing twice is safe.
    </p>
    <div class="row-inline">
      <label class="button-like" :class="{ disabled: busy }">
        {{ busy ? 'Importing…' : 'Import a zip…' }}
        <input type="file" accept=".zip,application/zip" hidden :disabled="busy" @change="upload" />
      </label>
      <a class="button-like" href="/api/v1/export" download>Export all my tasks</a>
    </div>
    <div v-if="summary" class="import-summary">
      <p>
        Added {{ summary.created }} tasks<template v-if="summary.skipped">, skipped {{ summary.skipped }} you already had</template>.
        <template v-if="summary.fields_added.length"> New fields: {{ summary.fields_added.join(', ') }}.</template>
      </p>
      <ul v-if="summary.problems.length" class="problems">
        <li v-for="p in summary.problems" :key="p.file"><code>{{ p.file }}</code>: {{ p.error }}</li>
      </ul>
    </div>
  </div>
</template>
