-- Recent orders with customer details
SELECT
    o.id, c.name AS customer_name, o.total_amount,
    o.status, o.payment_method, o.created_at
FROM orders o
JOIN customers c ON o.customer_id = c.id
WHERE o.total_amount > 100
ORDER BY o.created_at DESC;
