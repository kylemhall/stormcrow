import type { components } from './api/schema'

type Schemas = components['schemas']
export type Task = Schemas['Task']
export type Status = Schemas['Status']
export type Priority = Schemas['Priority']
export type FieldDef = Schemas['FieldDef']
export type FieldDefs = Schemas['FieldDefs']
export type FieldValue = Schemas['FieldValue']
export type Me = Schemas['Me']
export type Person = Schemas['Person']
export type SentItem = Schemas['SentItem']
export type TokenInfo = Schemas['TokenInfo']
export type CreatedToken = Schemas['CreatedToken']
export type ZohoSettings = Schemas['ZohoSettings']
export type ZohoInput = Schemas['ZohoInput']
export type ZohoSyncResult = Schemas['ZohoSyncResult']
export type ResolveResult = Schemas['ResolveResult']
export type ImportSummary = Schemas['ImportSummary']
export type NewSubmission = Schemas['NewSubmission']

export const STATUSES: readonly Status[] = ['inbox', 'backlog', 'focus', 'done']
export const STATUS_LABELS: Record<Status, string> = {
  inbox: 'Inbox', backlog: 'Backlog', focus: 'Focus', done: 'Done',
}
export function isStatus(s: string): s is Status {
  return (STATUSES as readonly string[]).includes(s)
}

// Low to high. The server sends the labels in /me, so these are only used
// until it has answered.
export const PRIORITIES: readonly Priority[] = ['whenever', 'soon', 'this_week', 'today', 'now']
export const DEFAULT_PRIORITY_LABELS: Record<Priority, string> = {
  whenever: 'No rush', soon: 'Soon', this_week: 'This week', today: 'Today', now: 'Now',
}
export function priorityRank(p: Priority): number {
  return PRIORITIES.indexOf(p)
}

export type FieldMap = Record<string, FieldValue[]>

// What the editor can change on a task. Status and order change by moving.
export interface TaskChanges {
  title?: string
  body?: string
  priority?: Priority
  fields?: FieldMap
}

export interface NewTaskInput {
  title: string
  body: string
  status: Status
  priority: Priority
  fields: FieldMap
}

// One change waiting to be sent. Every op is saved on the device first, so
// nothing is lost while offline or if the tab closes.
export type Op =
  | { seq?: number; kind: 'create'; taskId: string; at: string; task: NewTaskInput }
  | { seq?: number; kind: 'patch'; taskId: string; baseVersion: number; changes: TaskChanges }
  | { seq?: number; kind: 'move'; taskId: string; status: Status; afterId: string | null; beforeId: string | null }
  | { seq?: number; kind: 'delete'; taskId: string; baseVersion: number }
