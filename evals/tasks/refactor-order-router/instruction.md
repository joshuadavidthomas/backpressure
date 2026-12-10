# Refactor Order Routing & Billing Hotspots

The Python package under `/app/src/` handles warehouse order routing, inventory checks, invoice calculation, and receipt formatting. The test suite in `/app/tests/test_order_router.py` passes, but parts of the codebase have accumulated deep nesting and tangled conditional branches that make maintenance error-prone.

## Goal

Audit `/app/src/` to locate the highest-complexity hotspots and refactor them into clear, flat, maintainable code while keeping all public function signatures and behavior identical.

## Constraints

- Keep the existing public API (`models.py`, `inventory.py`, `router.route_order`, `billing.calculate_invoice`, `formatter.format_summary`) compatible with `/app/tests/test_order_router.py`.
- Leave already-clean modules and functions intact instead of churning the whole repository unnecessarily.
- Do not modify `/app/tests/test_order_router.py`.
- Verify with `pytest`.
