<script setup lang="ts">
import AccountSettings from '../components/settings/AccountSettings.vue'
import CaptureSettings from '../components/settings/CaptureSettings.vue'
import TransferSettings from '../components/settings/TransferSettings.vue'
import FieldDefsEditor from '../components/settings/FieldDefsEditor.vue'
import ZohoSettings from '../components/settings/ZohoSettings.vue'
</script>

<template>
  <section class="settings">
    <h2>Settings</h2>
    <AccountSettings />
    <CaptureSettings />
    <FieldDefsEditor />
    <ZohoSettings />
    <TransferSettings />
    <div class="settings-block">
      <h3>Keyboard</h3>
      <dl class="keys">
        <dt><kbd>n</kbd> / <kbd>/</kbd></dt><dd>capture a new task in the current list</dd>
        <dt><kbd>j</kbd> <kbd>k</kbd> or arrows</dt><dd>move the selection</dd>
        <dt><kbd>Enter</kbd></dt><dd>edit the selected task's title</dd>
        <dt><kbd>Esc</kbd></dt><dd>leave the field you are typing in</dd>
        <dt><kbd>1</kbd> <kbd>2</kbd> <kbd>3</kbd> <kbd>4</kbd> or <kbd>i</kbd> <kbd>b</kbd> <kbd>f</kbd> <kbd>d</kbd></dt><dd>move the selected task to Inbox, Backlog, Focus, Done</dd>
        <dt><kbd>+</kbd> <kbd>-</kbd></dt><dd>raise or lower the selected task's priority</dd>
        <dt><kbd>e</kbd></dt><dd>cycle the body between edit, split and preview</dd>
        <dt><kbd>⌘ Enter</kbd></dt><dd>save now (autosave runs anyway)</dd>
        <dt><kbd>Delete</kbd> twice</dt><dd>delete the selected task</dd>
        <dt><kbd>⌘ ,</kbd></dt><dd>open Settings</dd>
      </dl>
    </div>
  </section>
</template>
