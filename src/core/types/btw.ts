/** Mirror of `commands::llm::btw_history::BtwMessage` (serde camelCase). */

export type BtwMessageStatus = 'running' | 'complete' | 'error' | 'interrupted';

export interface BtwMessage {
  id: string;
  assistantId: string;
  topicId: string;
  question: string;
  answer: string;
  status: BtwMessageStatus;
  error: string | null;
  modelId: string | null;
  /** UNIX seconds. */
  createdAt: number;
  /** UNIX seconds. */
  updatedAt: number;
}
