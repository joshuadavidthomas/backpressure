"""Inventory query helpers."""

from __future__ import annotations

from models import OrderItem, Warehouse


def has_full_stock(warehouse: Warehouse, items: tuple[OrderItem, ...]) -> bool:
    """Return True when the warehouse can fulfill every line item."""
    return all(warehouse.stock.get(item.sku, 0) >= item.quantity for item in items)


def total_weight_grams(items: tuple[OrderItem, ...]) -> int:
    """Compute total shipment weight in grams."""
    return sum(item.weight_grams * item.quantity for item in items)
