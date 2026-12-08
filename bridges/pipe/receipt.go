package pipe

import "sync"

// Receipt says how far one other person got in a chat: a message reached them,
// or they saw it. With Mine, it says how far you got on another device.
type Receipt struct {
	Room   string `json:"room"`
	Person string `json:"person"`
	Seen   bool   `json:"seen"`
	// At is when it happened, in milliseconds, or 0 when the network does not say.
	At int64 `json:"at"`
	// IDs are the messages it names. Without them, it is about everything up to Upto.
	IDs  []string `json:"ids,omitempty"`
	Upto int64    `json:"upto,omitempty"`
	// Direct is a chat with one other person.
	Direct bool `json:"direct"`
	Mine   bool `json:"mine,omitempty"`
}

// A long time away brings many at once. Losing one only leaves an older mark.
const mostReceipts = 20000

var receipts = struct {
	sync.Mutex
	waiting []Receipt
	wake    chan struct{}
}{wake: make(chan struct{}, 1)}

// Hear keeps a receipt until Serve can tell still. It never waits.
func Hear(r Receipt) {
	receipts.Lock()
	if len(receipts.waiting) < mostReceipts {
		receipts.waiting = append(receipts.waiting, r)
	}
	receipts.Unlock()
	select {
	case receipts.wake <- struct{}{}:
	default:
	}
}

// Heard empties the queue.
func Heard() []Receipt {
	receipts.Lock()
	defer receipts.Unlock()
	all := receipts.waiting
	receipts.waiting = nil
	return all
}

// Serve sends what the person writes, one at a time. Receipts take the same
// turn, so still has saved a message before it hears what became of it.
func Serve(send func(line string)) {
	for {
		select {
		case line := <-Sends:
			send(line)
		case <-receipts.wake:
			for all := Heard(); len(all) > 0; {
				n := min(len(all), 500)
				Deliver(Object{"events": []Object{}, "receipts": all[:n]})
				all = all[n:]
			}
		}
	}
}
