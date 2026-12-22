CREATE TABLE categories (id INTEGER PRIMARY KEY, name TEXT);
CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT, email TEXT, city TEXT);
CREATE TABLE order_items (id INTEGER PRIMARY KEY, order_id INTEGER, product_id INTEGER, quantity INTEGER);
CREATE TABLE orders (
  id INTEGER PRIMARY KEY AUTOINCREMENT /* @comment:Order identifier */,
  customer_id INTEGER /* @comment:Customer reference */,
  total_amount DECIMAL(10,2) NOT NULL DEFAULT 0 /* @comment:Order total in USD */,
  status VARCHAR(24) NOT NULL DEFAULT 'pending' /* @comment:Payment status */,
  payment_method VARCHAR(50) /* @comment:Payment channel */,
  created_at DATETIME DEFAULT CURRENT_TIMESTAMP /* @comment:Creation time (UTC) */
);
CREATE TABLE payments (id INTEGER PRIMARY KEY, order_id INTEGER, amount DECIMAL(10,2), payment_method TEXT, paid_at DATETIME);
CREATE TABLE products (id INTEGER PRIMARY KEY, name TEXT, category_id INTEGER, price DECIMAL(10,2), stock INTEGER);
CREATE TABLE reviews (id INTEGER PRIMARY KEY, product_id INTEGER, customer_id INTEGER, rating INTEGER, comment TEXT);
CREATE TABLE users (id INTEGER PRIMARY KEY, username TEXT, email TEXT, role TEXT);
CREATE VIEW paid_orders AS SELECT * FROM orders WHERE status='paid';
CREATE VIEW customer_totals AS SELECT c.name, SUM(o.total_amount) AS total_amount FROM orders o JOIN customers c ON c.id=o.customer_id GROUP BY c.id;
CREATE INDEX idx_customer ON orders(customer_id);
CREATE INDEX idx_created_at ON orders(created_at);
INSERT INTO categories VALUES (1,'Electronics'),(2,'Furniture'),(3,'Accessories');
INSERT INTO products VALUES (1,'Studio Headphones',1,299,42),(2,'Desk Lamp',2,129,100),(3,'USB-C Cable',3,19.9,32),(4,'Mechanical Keyboard',1,189,72),(5,'Desk Mat',3,35,49),(6,'Office Chair',2,599,12);
INSERT INTO customers (name) VALUES
('Olivia Martin'),
('Jackson Lee'),
('Sophia Brown'),
('Noah Williams'),
('Emma Davis'),
('Ethan Wilson'),
('Isabella Garcia'),
('Liam Anderson'),
('Mia Taylor'),
('Lucas Harris'),
('Amelia Clark'),
('James Walker'),
('Ava Wright'),
('Henry Wilson'),
('Abigail Young'),
('Michael Scott'),
('Grace Moore'),
('Ella Thomas'),
('Leo Parker'),
('Emily Johnson'),
('Daniel Hall'),
('Sofia White'),
('Amir Cooper'),
('Harper Hill'),
('Jack Lewis'),
('Alex Morgan'),
('Chloe King'),
('Ben Wright'),
('Felix Myers'),
('Lucas Baker');
