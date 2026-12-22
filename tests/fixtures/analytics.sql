CREATE TABLE events (
    event_id UUID PRIMARY KEY NOT NULL,
    event_type VARCHAR(40) NOT NULL,
    payload JSONB,
    amount NUMERIC(12,2),
    recorded_at TIMESTAMPTZ NOT NULL
  );
  INSERT INTO events VALUES
   ('13d5691d-5182-4fd2-a619-930cf2490d51','payment','{"source":"web"}',299.95,'2025-06-18 14:32:08+00'),
   ('a5d29d3e-68bc-4616-8299-89c499e60403','refund','{"source":"app"}',19.99,'2025-06-18 13:52:14+00');
  CREATE INDEX idx_event_type ON events(event_type);
