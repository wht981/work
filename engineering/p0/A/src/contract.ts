export type Change = { draft: string; revision: number }
export type Delivery = Change & { title: string; version: string }
export type Reply<T> = { value: T } | { error: 'sender' | 'invalid' | 'stale' | 'storage' }

export interface Bridge {
  read(): Promise<Reply<Delivery>>
  save(change: Change): Promise<Reply<number>>
}

declare global {
  interface Window { work: Bridge }
}

declare global {
  interface Window {
    workMode?: string
    notifyTest?: (event: 'ready' | 'done' | 'failed') => void
  }
}
