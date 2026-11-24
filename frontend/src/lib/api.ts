import createClient from 'openapi-fetch'
import type { paths } from '../api/schema'
import type {
  CreatedToken, FieldDefs, ImportSummary, Me, NewSubmission, NewTaskInput, Person, ResolveResult, SentItem, Status,
  Task, TaskChanges, TokenInfo, ZohoInput, ZohoSettings, ZohoSyncResult,
} from '../types'

// The server answered with an error.
export class ApiError extends Error {
  constructor(public status: number, message: string, public body: unknown) {
    super(message)
  }
}

// The server could not be reached at all.
export class NetworkError extends Error {}

// Api is the only seam between the UI and the server, so tests can plug in
// a fake.
export interface Api {
  me(): Promise<Me>
  listTasks(): Promise<Task[]>
  createTask(id: string, input: NewTaskInput): Promise<Task>
  patchTask(id: string, baseVersion: number, changes: TaskChanges): Promise<Task>
  moveTask(id: string, status: Status, afterId: string | null, beforeId: string | null): Promise<Task>
  deleteTask(id: string, baseVersion: number): Promise<void>
  getFields(): Promise<FieldDefs>
  putFields(defs: FieldDefs): Promise<FieldDefs>
  resolve(fieldKey: string, url: string): Promise<ResolveResult>
  people(): Promise<Person[]>
  submit(input: NewSubmission): Promise<SentItem>
  sent(): Promise<SentItem[]>
  tokens(): Promise<TokenInfo[]>
  createToken(name: string): Promise<CreatedToken>
  deleteToken(id: string): Promise<void>
  getZoho(): Promise<ZohoSettings>
  putZoho(input: ZohoInput): Promise<ZohoSettings>
  deleteZoho(): Promise<void>
  testZoho(): Promise<{ ok: boolean; error?: string | null }>
  putZohoSync(desk: boolean, projects: boolean): Promise<ZohoSettings>
  zohoSync(force: boolean): Promise<ZohoSyncResult>
  importZip(file: Blob): Promise<ImportSummary>
  logout(): Promise<void>
}

const client = createClient<paths>({ baseUrl: '/' })

// Every change carries this header; the server refuses changes without it,
// which a page on another site can't add.
client.use({
  onRequest({ request }) {
    request.headers.set('x-stormcrow', '1')
    return request
  },
})

type Result<T> = { data?: T; error?: unknown; response: Response }

async function call<T>(run: () => Promise<Result<T>>): Promise<T> {
  let result: Result<T>
  try {
    result = await run()
  } catch (e) {
    throw new NetworkError(e instanceof Error ? e.message : String(e))
  }
  const { data, error, response } = result
  if (!response.ok) {
    const message = (error as { error?: string } | undefined)?.error ?? response.statusText ?? `HTTP ${response.status}`
    throw new ApiError(response.status, message, error)
  }
  return data as T
}

export const api: Api = {
  me: () => call(() => client.GET('/api/v1/me')),
  listTasks: () => call(() => client.GET('/api/v1/tasks')),
  createTask: (id, input) => call(() => client.POST('/api/v1/tasks', { body: { id, ...input } })),
  patchTask: (id, baseVersion, changes) =>
    call(() =>
      client.PATCH('/api/v1/tasks/{id}', {
        params: { path: { id }, header: { 'If-Match': String(baseVersion) } },
        body: changes,
      }),
    ),
  moveTask: (id, status, afterId, beforeId) =>
    call(() => client.POST('/api/v1/tasks/{id}/move', { params: { path: { id } }, body: { status, after_id: afterId, before_id: beforeId } })),
  deleteTask: (id, baseVersion) =>
    call(() => client.DELETE('/api/v1/tasks/{id}', { params: { path: { id }, header: { 'If-Match': String(baseVersion) } } })),
  getFields: () => call(() => client.GET('/api/v1/fields')),
  putFields: (defs) => call(() => client.PUT('/api/v1/fields', { body: defs })),
  resolve: (fieldKey, url) => call(() => client.POST('/api/v1/resolve', { body: { field_key: fieldKey, url } })),
  people: () => call(() => client.GET('/api/v1/people')),
  submit: (input) => call(() => client.POST('/api/v1/submissions', { body: input })),
  sent: () => call(() => client.GET('/api/v1/submissions/sent')),
  tokens: () => call(() => client.GET('/api/v1/tokens')),
  createToken: (name) => call(() => client.POST('/api/v1/tokens', { body: { name } })),
  deleteToken: (id) => call(() => client.DELETE('/api/v1/tokens/{id}', { params: { path: { id } } })),
  getZoho: () => call(() => client.GET('/api/v1/settings/zoho')),
  putZoho: (input) => call(() => client.PUT('/api/v1/settings/zoho', { body: input })),
  deleteZoho: () => call(() => client.DELETE('/api/v1/settings/zoho')),
  testZoho: () => call(() => client.POST('/api/v1/settings/zoho/test')),
  putZohoSync: (desk, projects) => call(() => client.PUT('/api/v1/settings/zoho/sync', { body: { desk, projects } })),
  zohoSync: (force) => call(() => client.POST('/api/v1/zoho/sync', { params: { query: { force } } })),
  importZip: (file) => {
    const form = new FormData()
    form.append('file', file)
    return call(() =>
      client.POST('/api/v1/import', { body: form as never, bodySerializer: (body: unknown) => body as FormData }),
    )
  },
  logout: async () => {
    let response: Response
    try {
      response = await fetch('/auth/logout', { method: 'POST', headers: { 'x-stormcrow': '1' } })
    } catch (e) {
      throw new NetworkError(e instanceof Error ? e.message : String(e))
    }
    if (!response.ok) throw new ApiError(response.status, response.statusText, null)
  },
}

// Errors worth retrying later rather than giving up on the change.
export function isTransient(e: unknown): boolean {
  return e instanceof NetworkError || (e instanceof ApiError && (e.status >= 500 || e.status === 429 || e.status === 408))
}
