//go:build mage

package main

import "fmt"

// Build builds the app.
func Build() {
	fmt.Println("mage build")
}

// InstallDeps installs the dependencies.
func InstallDeps() {
	fmt.Println("mage installDeps")
}
