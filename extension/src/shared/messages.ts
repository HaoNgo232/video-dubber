import type {
  CancelRequest,
  DubBatchRequest,
  DubBatchResponse,
  HealthResponse,
  TranscribeUrlRequest,
  TranscribeUrlResponse
} from '../lib/companionClient'
import type {SubtitleStyle} from '../lib/subtitleStyle'

export type BackgroundMessage =
  | {type: 'HEALTH_CHECK'; port?: number}
  | {type: 'DUB_BATCH'; port?: number; payload: DubBatchRequest}
  | {type: 'CANCEL_DUB'; port?: number; payload: CancelRequest}
  | {type: 'TRANSCRIBE_URL'; port?: number; payload: TranscribeUrlRequest}
  | {type: 'PUSH_STYLE'; port?: number; payload: SubtitleStyle}
  | {type: 'GET_TIMEDTEXT_URL'; videoId: string}

export type MessageResult<T> =
  | {ok: true; data: T}
  | {ok: false; error: string}

export type HealthCheckResult = MessageResult<HealthResponse>
export type DubBatchResult = MessageResult<DubBatchResponse>
export type TranscribeUrlResult = MessageResult<TranscribeUrlResponse>
