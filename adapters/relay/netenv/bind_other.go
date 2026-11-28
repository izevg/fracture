//go:build !darwin

package netenv

func bindIfIndex(_ uintptr, _ string, _ int) error {
	return nil
}
