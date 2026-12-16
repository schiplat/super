/** Structured audit stream records (`logs/audit.jsonl`) and API shapes. */

export interface AuditActor {
  id?: string
  name?: string
  role?: string
  credential?: string
}

export interface AuditRecord {
  schema?: number
  ts?: string
  event?: string
  outcome?: string
  actor?: AuditActor
  ip?: string
  ua?: string
  request_id?: string
  method?: string
  path?: string
  status?: number
  detail?: string
  sub?: string
  email?: string
  program?: string
  rule?: string
  severity?: string
  seq?: number
  prev_hash?: string
  hash?: string
  hmac?: string
  [key: string]: unknown
}

export interface AuditQueryResponse {
  records: AuditRecord[]
  total: number
  limit: number
  offset: number
  has_more: boolean
}

export interface AuditVerifyError {
  file: string
  line: number
  seq?: number
  reason: string
}

export interface AuditVerifyReport {
  ok: boolean
  dir: string
  files: number
  records: number
  chained_records: number
  skipped_legacy: number
  head_seq?: number | null
  head_hash?: string | null
  hmac_checked: boolean
  errors: AuditVerifyError[]
}
