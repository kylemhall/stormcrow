<script setup lang="ts">
import { computed } from 'vue'
import { session, tasks } from '../stores'

const reasons: Record<string, string> = {
  not_allowed: 'Stormcrow is for ByWater Solutions staff. Sign in with your bywatersolutions.com Google account.',
  cancelled: 'Sign-in was cancelled.',
  failed: 'Sign-in didn\'t work. Please try again.',
  invalid: 'Sign-in didn\'t work. Please try again.',
}

const error = computed(() => {
  const reason = new URLSearchParams(location.search).get('signin_error')
  return reason ? (reasons[reason] ?? reasons.failed) : ''
})

const offline = computed(() => session.state.status === 'offline-unknown')
const pending = computed(() => tasks.pendingCount.value)

function signIn() {
  const here = location.pathname === '/' ? '/' : location.pathname
  location.href = `/auth/login?return_to=${encodeURIComponent(here)}`
}
</script>

<template>
  <main class="signin">
    <h1>Stormcrow</h1>
    <p class="muted">Your Inbox, Backlog and Focus, and a way for colleagues to hand you things.</p>
    <p v-if="error" class="banner warn">{{ error }}</p>
    <template v-if="offline">
      <p class="banner warn">You're offline, and this device has no saved lists yet. Connect to sign in.</p>
    </template>
    <template v-else>
      <p v-if="pending" class="banner warn">
        {{ pending === 1 ? '1 change' : `${pending} changes` }} on this device will sync once you sign in again.
      </p>
      <button class="primary big" @click="signIn">Sign in with Google</button>
    </template>
  </main>
</template>
