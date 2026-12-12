package host

import "sync"

// outbox queues messages for one writer goroutine, so the Host never
// blocks on a slow peer while it holds its lock. A peer that falls more
// than max bytes behind is cut off (spec §13.4: a slow client must not
// delay the others).
type outbox struct {
	mu     sync.Mutex
	q      [][]byte
	bytes  int
	max    int
	wake   chan struct{}
	closed bool
	done   chan struct{}
}

func newOutbox(max int) *outbox {
	return &outbox{max: max, wake: make(chan struct{}, 1), done: make(chan struct{})}
}

// push queues one message and reports false once the outbox is closed or
// overflowed.
func (o *outbox) push(b []byte) bool {
	o.mu.Lock()
	if o.closed {
		o.mu.Unlock()
		return false
	}
	if o.bytes+len(b) > o.max {
		o.closed = true
		o.q = nil
		o.mu.Unlock()
		o.signal()
		return false
	}
	o.q = append(o.q, b)
	o.bytes += len(b)
	o.mu.Unlock()
	o.signal()
	return true
}

func (o *outbox) signal() {
	select {
	case o.wake <- struct{}{}:
	default:
	}
}

// close stops the outbox after what is queued has been written.
func (o *outbox) close() {
	o.mu.Lock()
	o.closed = true
	o.mu.Unlock()
	o.signal()
}

// run writes queued messages until the outbox is closed and empty or a
// write fails, then closes done.
func (o *outbox) run(write func([]byte) error) {
	defer close(o.done)
	for {
		o.mu.Lock()
		if len(o.q) == 0 {
			closed := o.closed
			o.mu.Unlock()
			if closed {
				return
			}
			<-o.wake
			continue
		}
		b := o.q[0]
		o.q[0] = nil
		o.q = o.q[1:]
		o.bytes -= len(b)
		o.mu.Unlock()
		if write(b) != nil {
			o.mu.Lock()
			o.closed = true
			o.q = nil
			o.mu.Unlock()
			return
		}
	}
}
