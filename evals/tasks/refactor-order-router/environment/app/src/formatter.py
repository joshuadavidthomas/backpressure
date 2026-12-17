"""Order summary formatting helpers."""

from __future__ import annotations

from models import Invoice, Order, RouteDecision


def format_cents(cents: int) -> str:
    """Format integer cents as a USD string."""
    sign = "-" if cents < 0 else ""
    whole, frac = divmod(abs(cents), 100)
    return f"{sign}${whole}.{frac:02d}"


def format_summary(order: Order, decision: RouteDecision, invoice: Invoice | None) -> str:
    """Format a compact one-line summary for logs and customer receipts."""
    if decision.status != "routed":
        return f"Order {order.order_id}: REJECTED ({decision.reason or 'unknown'})"
    total = format_cents(invoice.total_cents) if invoice is not None else "n/a"
    return (
        f"Order {order.order_id}: {decision.warehouse_id} via {decision.carrier} "
        f"({decision.estimated_days}d) total={total}"
    )
