#include <stdio.h>

#include "greet.h"
#include "version.h"

// greets each name it reads; with an argument, says its version
int main(int argc, char **argv) {
    (void)argv;
    if (argc > 1) return puts(VERSION) < 0;
    char name[100];
    while (scanf("%99s", name) == 1) greet(name);
    return 0;
}
