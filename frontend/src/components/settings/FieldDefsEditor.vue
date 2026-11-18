<script setup lang="ts">
import { ref, watch } from 'vue'
import { fields } from '../../stores'
import { errorMessage, notify } from '../../lib/notices'
import type { FieldDef } from '../../types'

interface Row {
  key: string
  label: string
  type: string
  repeatable: boolean
  resolverType: string
  pattern: string
  labelTemplate: string
}

const rows = ref<Row[]>([])
const dirty = ref(false)

function fromDefs(defs: FieldDef[]): Row[] {
  return defs.map((d) => ({
    key: d.key,
    label: d.label ?? '',
    type: d.type,
    repeatable: d.repeatable ?? false,
    resolverType: d.resolver?.type ?? '',
    pattern: d.resolver?.pattern ?? '',
    labelTemplate: d.resolver?.label ?? '',
  }))
}

function toDefs(): FieldDef[] {
  return rows.value.map((r) => ({
    key: r.key.trim(),
    label: r.label.trim(),
    type: r.type as FieldDef['type'],
    repeatable: r.repeatable,
    resolver:
      r.type === 'link' && r.resolverType
        ? { type: r.resolverType, pattern: r.pattern || undefined, label: r.labelTemplate || undefined }
        : null,
  }))
}

function reset() {
  rows.value = fromDefs(fields.state.defs)
  dirty.value = false
}

watch(() => fields.state.defs, reset, { immediate: true, deep: true })

function add() {
  rows.value.push({ key: '', label: '', type: 'link', repeatable: true, resolverType: '', pattern: '', labelTemplate: '' })
  dirty.value = true
}
function remove(i: number) {
  rows.value.splice(i, 1)
  dirty.value = true
}
async function save() {
  try {
    await fields.save(toDefs())
    dirty.value = false
    notify('Fields saved')
  } catch (e) {
    notify(errorMessage(e), 'error')
  }
}
</script>

<template>
  <div class="settings-block">
    <h3>Custom fields</h3>
    <p class="muted">
      Fields appear on every task, and as front-matter keys in exports. Link fields can turn a pasted URL into a label:
      <em>regex</em> expands a template like <code>${1}</code> from the match, <em>slack</em> reads the channel and timestamp
      from a permalink, <em>zoho_desk</em> asks Zoho Desk for the ticket number and subject.
    </p>
    <table class="defs" @input="dirty = true" @change="dirty = true">
      <thead>
        <tr><th>Key</th><th>Label</th><th>Type</th><th>Repeatable</th><th>Resolver</th><th>Pattern</th><th>Label template</th><th></th></tr>
      </thead>
      <tbody>
        <tr v-for="(r, i) in rows" :key="i">
          <td><input v-model="r.key" placeholder="zoho" /></td>
          <td><input v-model="r.label" placeholder="Zoho ticket" /></td>
          <td>
            <select v-model="r.type"><option value="link">link</option><option value="text">text</option></select>
          </td>
          <td><input v-model="r.repeatable" type="checkbox" /></td>
          <td>
            <select v-model="r.resolverType" :disabled="r.type !== 'link'">
              <option value="">none</option>
              <option value="regex">regex</option>
              <option value="slack">slack</option>
              <option value="zoho_desk">zoho_desk</option>
            </select>
          </td>
          <td><input v-model="r.pattern" :disabled="r.resolverType !== 'regex'" placeholder="session_[A-Za-z0-9]+" /></td>
          <td><input v-model="r.labelTemplate" :disabled="r.resolverType !== 'regex'" placeholder="${0}" /></td>
          <td><button class="icon" title="Remove" @click="remove(i)">×</button></td>
        </tr>
      </tbody>
    </table>
    <div class="row-inline" style="margin-top: 8px">
      <button @click="add">+ Add field</button>
      <button class="primary" :disabled="!dirty" @click="save">Save fields</button>
      <button :disabled="!dirty" @click="reset">Reset</button>
      <span v-if="fields.state.error" class="muted">{{ fields.state.error }}</span>
    </div>
  </div>
</template>
