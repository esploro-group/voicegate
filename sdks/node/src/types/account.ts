/**
 * Account type definitions
 */

/** Usage for one engine and model */
export interface ModelUsage {
  /** Engine name, as in a transcript's `metadata.asr.engine` (`tinyasr`, `whisper`) */
  engine: string;

  /** Model identifier, as in `metadata.asr.model_id` */
  modelId: string;

  /** Model revision, as in `metadata.asr.model_revision`, when known */
  modelRevision?: string;

  /** Seconds of audio transcribed with this model */
  durationSeconds: number;

  /** Completed jobs with this model */
  jobCount: number;
}

/** Audio processed by a tenant (a desk or team) */
export interface AccountUsage {
  /** Seconds of audio transcribed, over all engines and models */
  totalDurationSeconds: number;

  /** Completed jobs, over all engines and models */
  jobCount: number;

  /** The same totals split by engine, model id and model revision */
  byModel: ModelUsage[];
}

/** Account information returned by `GET /account` */
export interface Account {
  /** Contact email recorded for the tenant */
  email: string;

  /** Audio processed by the tenant since it was created */
  usage: AccountUsage;
}
