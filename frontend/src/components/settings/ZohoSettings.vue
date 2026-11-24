<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { api } from '../../lib/api'
import { errorMessage, notify } from '../../lib/notices'
import { tasks } from '../../stores'
import type { ZohoSettings } from '../../types'

const SCOPES = 'Desk.tickets.READ,Desk.basic.READ,ZohoProjects.portals.READ,ZohoProjects.tasks.READ'

const settings = ref<ZohoSettings | null>(null)
const form = reactive({
  client_id: '', client_secret: '', refresh_token: '', accounts_url: '', desk_url: '', org_id: '', projects_url: '',
  portal_id: '',
})
const busy = ref('')

function show(s: ZohoSettings) {
  settings.value = s
  form.client_id = s.client_id
  form.accounts_url = s.accounts_url
  form.desk_url = s.desk_url
  form.org_id = s.org_id
  form.projects_url = s.projects_url
  form.portal_id = s.portal_id
}

async function load() {
  try {
    show(await api.getZoho())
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
    show(await api.putZoho({ ...form }))
    form.client_secret = form.refresh_token = ''
    notify('Zoho credentials saved')
  })
}
function test() {
  void run('test', async () => {
    const result = await api.testZoho()
    if (result.ok) notify('Zoho answered; the credentials work')
    else notify(result.error ?? 'Zoho did not accept the credentials', 'error')
  })
}
function remove() {
  void run('remove', async () => {
    await api.deleteZoho()
    await load()
    notify('Zoho credentials removed')
  })
}

function setSync(desk: boolean, projects: boolean) {
  void run('sync-choice', async () => {
    show(await api.putZohoSync(desk, projects))
    if (desk || projects) await syncNow()
  })
}

async function syncNow() {
  const result = await tasks.syncZoho(true)
  await load()
  if (!result) return
  if (!result.ran) {
    notify('Synced moments ago; try again in half a minute')
  } else if (result.last_error) {
    notify(result.last_error, 'error')
  } else {
    const parts = [
      result.created && `${result.created} new`,
      result.updated && `${result.updated} updated`,
      result.closed && `${result.closed} moved to Done`,
    ].filter(Boolean)
    notify(parts.length ? `Zoho sync: ${parts.join(', ')}` : 'Zoho sync: nothing new')
  }
}

function when(at: string | null | undefined): string {
  return at ? new Date(at).toLocaleString() : 'never'
}

onMounted(load)
</script>

<template>
  <div class="settings-block">
    <h3>Zoho</h3>
    <p class="muted">
      Used by the <code>zoho_desk</code> resolver to turn a pasted ticket link into “ticket number: subject”, and to sync
      your Zoho work below. Make a Self Client in the Zoho API console and give the refresh token these scopes:
      <code>{{ SCOPES }}</code>. The secret and refresh token are stored encrypted on the server and never shown again.
      Status: <strong>{{ settings?.configured ? 'configured' : 'not configured' }}</strong>
    </p>
    <div class="form-grid">
      <label for="zoho-client-id">Client ID</label><input id="zoho-client-id" v-model="form.client_id" autocomplete="off" />
      <label for="zoho-secret">Client secret</label><input id="zoho-secret" v-model="form.client_secret" type="password" autocomplete="off" :placeholder="settings?.configured ? 'saved; enter to replace' : ''" />
      <label for="zoho-refresh">Refresh token</label><input id="zoho-refresh" v-model="form.refresh_token" type="password" autocomplete="off" :placeholder="settings?.configured ? 'saved; enter to replace' : ''" />
      <label for="zoho-accounts">Accounts URL</label><input id="zoho-accounts" v-model="form.accounts_url" placeholder="https://accounts.zoho.com" />
      <label for="zoho-desk">Desk URL</label><input id="zoho-desk" v-model="form.desk_url" placeholder="https://desk.zoho.com" />
      <label for="zoho-org">Desk org ID</label><input id="zoho-org" v-model="form.org_id" />
      <label for="zoho-projects">Projects URL</label><input id="zoho-projects" v-model="form.projects_url" placeholder="https://projects.zoho.com" />
      <label for="zoho-portal">Projects portal ID</label><input id="zoho-portal" v-model="form.portal_id" inputmode="numeric" placeholder="only needed if you belong to several portals" />
    </div>
    <div class="row-inline" style="margin-top: 8px">
      <button class="primary" :disabled="!!busy || !form.client_id || !form.client_secret || !form.refresh_token" @click="save">Save credentials</button>
      <button :disabled="!!busy || !settings?.configured" @click="test">Test connection</button>
      <button class="subtle" :disabled="!!busy || !settings?.configured" @click="remove">Remove</button>
    </div>
  </div>

  <div class="settings-block">
    <h3>Sync from Zoho</h3>
    <p class="muted">
      Your open tickets and project tasks arrive in your Inbox, with a priority taken from Zoho, and keep a link back.
      After that they are yours to move and reprioritize. When one is closed, completed or reassigned in Zoho, it moves to
      Done. Stormcrow checks every few minutes while it is open, and never changes anything in Zoho.
    </p>
    <div class="checks">
      <label>
        <input type="checkbox" :checked="settings?.desk_sync" :disabled="!!busy || !settings"
          @change="setSync(($event.target as HTMLInputElement).checked, !!settings?.projects_sync)" />
        Desk tickets assigned to me
      </label>
      <label>
        <input type="checkbox" :checked="settings?.projects_sync" :disabled="!!busy || !settings"
          @change="setSync(!!settings?.desk_sync, ($event.target as HTMLInputElement).checked)" />
        Projects tasks assigned to me
      </label>
    </div>
    <p v-if="settings?.desk_sync || settings?.projects_sync" class="muted">
      Last sync: {{ when(settings?.last_synced_at) }}
      <span v-if="settings?.last_error" class="error-text"> · {{ settings.last_error }}</span>
    </p>
    <div class="row-inline">
      <button :disabled="!!busy || !(settings?.desk_sync || settings?.projects_sync)" @click="run('sync', syncNow)">Sync now</button>
    </div>
  </div>
</template>
