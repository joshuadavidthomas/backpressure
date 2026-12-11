"""Domain models for order routing and billing."""

from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True)
class OrderItem:
    sku: str
    quantity: int
    unit_cents: int
    category: str
    hazmat: bool = False
    cold_chain: bool = False
    weight_grams: int = 200


@dataclass(frozen=True)
class Warehouse:
    warehouse_id: str
    region: str
    stock: dict[str, int]
    supports_hazmat: bool = False
    supports_cold_chain: bool = False
    express_cutoff_hour: int = 16
    handling_cents: int = 300


@dataclass(frozen=True)
class Order:
    order_id: str
    customer_tier: str  # "standard", "plus", "enterprise"
    destination_region: str
    country: str
    expedited: bool
    hour_utc: int
    items: tuple[OrderItem, ...]
    coupon_code: str | None = None
    tax_exempt: bool = False


@dataclass(frozen=True)
class RouteDecision:
    status: str  # "routed" or "rejected"
    warehouse_id: str | None
    carrier: str | None
    estimated_days: int | None
    reason: str | None = None


@dataclass(frozen=True)
class Invoice:
    subtotal_cents: int
    discount_cents: int
    shipping_cents: int
    surcharge_cents: int
    tax_cents: int
    total_cents: int
