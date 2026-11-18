<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { api } from '../../lib/api'
import { errorMessage, notify } from '../../lib/notices'
import type { ZohoSettings } from '../../types'

const settings = ref<ZohoSettings | null>(null)
const form = reactive({ client_id: '', client_secret: '', refresh_token: '', accounts_url: '', desk_url: '', org_id: '' })
const busy = ref('')

async function load() {
  try {
    settings.value = await api.getZoho()
    form.client_id = settings.value.client_id
    form.accounts_url = settings.value.accounts_url
    form.desk_url = settings.value.desk_url
    form.org_id = settings.value.org_id
  } catch (e) {
    notify(errorMessage(e), 'error')
  }
}

async function run(what: string, fn: () => Promise<void>) {
  busy.value = what
  try {
    await fn()
  } catch (e) {
    notify(errorMessage(e), 'error')
  } finally {
    busy.value = ''
  }
}

function save() {
  void run('save', async () => {
    settings.value = await api.putZoho({ ...form })
    form.client_secret = form.refresh_token = ''
    notify('Zoho credentials saved')
  })
}
function test() {
  void run('test', async () => {
    const result = await api.testZoho()
    if (result.ok) notify('Zoho Desk answered; the credentials work')
    else notify(result.error ?? 'Zoho Desk did not accept the credentials', 'error')
  })
}
function remove() {
  void run('remove', async () => {
    await api.deleteZoho()
    await load()
    notify('Zoho credentials removed')
  })
}

onMounted(load)
</script>

<template>
  <div class="settings-block">
    <h3>Zoho Desk</h3>
    <p class="muted">
      Used by the <code>zoho_desk</code> resolver to turn a pasted ticket link into “ticket number: subject”. The secret and
      refresh token are stored encrypted on the server and never shown again.
      Status: <strong>{{ settings?.configured ? 'configured' : 'not configured' }}</strong>
    </p>
    <div class="form-grid">
      <label for="zoho-client-id">Client ID</label><input id="zoho-client-id" v-model="form.client_id" autocomplete="off" />
      <label for="zoho-secret">Client secret</label><input id="zoho-secret" v-model="form.client_secret" type="password" autocomplete="off" :placeholder="settings?.configured ? 'saved; enter to replace' : ''" />
      <label for="zoho-refresh">Refresh token</label><input id="zoho-refresh" v-model="form.refresh_token" type="password" autocomplete="off" :placeholder="settings?.configured ? 'saved; enter to replace' : ''" />
      <label for="zoho-accounts">Accounts URL</label><input id="zoho-accounts" v-model="form.accounts_url" placeholder="https://accounts.zoho.com" />
      <label for="zoho-desk">Desk URL</label><input id="zoho-desk" v-model="form.desk_url" placeholder="https://desk.zoho.com" />
      <label for="zoho-org">Org ID</label><input id="zoho-org" v-model="form.org_id" />
    </div>
    <div class="row-inline" style="margin-top: 8px">
      <button class="primary" :disabled="!!busy || !form.client_id || !form.client_secret || !form.refresh_token" @click="save">Save credentials</button>
      <button :disabled="!!busy || !settings?.configured" @click="test">Test connection</button>
      <button class="subtle" :disabled="!!busy || !settings?.configured" @click="remove">Remove</button>
    </div>
  </div>
</template>
