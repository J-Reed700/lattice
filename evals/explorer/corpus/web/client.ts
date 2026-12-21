// TypeScript HTTP client for the Meridian Ledger REST API.

export const DEFAULT_CLIENT_TIMEOUT_MS = 10_000;
export const IDEMPOTENCY_HEADER = "X-Idempotency-Key";

export interface InvoiceSummary {
  invoiceId: string;
  currency: "USD" | "EUR" | "GBP";
  subtotalCents: number;
  totalCents: number;
  overdue: boolean;
  graceDaysApplied: number;
}

export interface DunningRunResult {
  scheduledCount: number;
  deadLetteredCount: number;
}

export interface TrialBalanceRow {
  currency: "USD" | "EUR" | "GBP";
  accountKind: string;
  totalDebits: number;
  totalCredits: number;
}

const CURRENCY_SYMBOL: Record<InvoiceSummary["currency"], string> = {
  USD: "$",
  EUR: "€",
  GBP: "£",
};

/**
 * Formats an integer cent amount for display.
 */
export function formatCents(cents: number, currency: InvoiceSummary["currency"]): string {
  const whole = Math.floor(cents / 100);
  const frac = Math.abs(cents % 100)
    .toString()
    .padStart(2, "0");
  return `${CURRENCY_SYMBOL[currency]}${whole}.${frac}`;
}

export class MeridianClient {
  constructor(
    private readonly baseUrl: string,
    private readonly timeoutMs: number = DEFAULT_CLIENT_TIMEOUT_MS,
  ) {}

  async fetchInvoiceSummary(invoiceId: string): Promise<InvoiceSummary> {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), this.timeoutMs);
    try {
      const res = await fetch(
        `${this.baseUrl}/api/v1/invoices/${encodeURIComponent(invoiceId)}/summary`,
        { signal: controller.signal },
      );
      if (!res.ok) {
        throw new Error(`invoice summary failed: ${res.status}`);
      }
      return (await res.json()) as InvoiceSummary;
    } finally {
      clearTimeout(timer);
    }
  }

  async triggerDunningRun(idempotencyKey: string): Promise<DunningRunResult> {
    const res = await fetch(`${this.baseUrl}/api/v1/dunning/run`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        [IDEMPOTENCY_HEADER]: idempotencyKey,
      },
      body: JSON.stringify({ source: "web-client" }),
    });
    if (!res.ok) {
      throw new Error(`dunning run failed: ${res.status}`);
    }
    return (await res.json()) as DunningRunResult;
  }

  async fetchTrialBalance(): Promise<TrialBalanceRow[]> {
    const res = await fetch(`${this.baseUrl}/api/v1/ledger/trial-balance`);
    if (!res.ok) {
      throw new Error(`trial balance failed: ${res.status}`);
    }
    return (await res.json()) as TrialBalanceRow[];
  }
}
